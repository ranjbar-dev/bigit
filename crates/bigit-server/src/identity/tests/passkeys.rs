use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_cbor_2::Value::{Bytes, Integer, Map, Text};

const REGISTER: &str = "/user/webauthn/register";
const LOGIN: &str = "/auth/webauthn/login";

async fn start(pool: &PgPool, path: &str, session: Option<&TestSession>) -> (Value, TestSession) {
    let response = send(pool, "POST", &format!("{path}/start"), session, json!({})).await;
    assert_eq!(response.status(), 200);
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("Max-Age=300; Path=/; HttpOnly; Secure; SameSite=Strict"));
    let mut cookie = cookie.split(';').next().unwrap().to_owned();
    if let Some(s) = session {
        cookie.push_str("; ");
        cookie.push_str(&s.cookie);
    }
    let session = TestSession {
        cookie,
        csrf: session.map(|s| s.csrf.clone()).unwrap_or_default(),
        user_id: session.map_or(0, |s| s.user_id),
    };
    (json_body(response).await["public_key"].clone(), session)
}

// Construct a standards-format ES256 attestation and signed assertions using
// fresh key material. No persisted test credentials or bypassed verification.
struct Device {
    key: SigningKey,
    id: [u8; 32],
    handle: Value,
    rp_hash: [u8; 32],
}
impl Device {
    fn new(options: &Value) -> Self {
        let key =
            SigningKey::from_slice(&digest(crypto::token().unwrap().expose_secret())).unwrap();
        let id = digest(crypto::token().unwrap().expose_secret());
        Self {
            key,
            id,
            handle: options["user"]["id"].clone(),
            rp_hash: digest(options["rp"]["id"].as_str().unwrap()),
        }
    }
    fn client_data(options: &Value, kind: &str) -> String {
        json!({"type":format!("webauthn.{kind}"),"origin":bigit_mail::origin(),"challenge":options["challenge"],"crossOrigin":false}).to_string()
    }
    fn register(&self, options: &Value) -> Value {
        let point = self.key.verifying_key().to_sec1_point(false);
        let cose = Map([
            (Integer(1), Integer(2)),
            (Integer(3), Integer(-7)),
            (Integer(-1), Integer(1)),
            (Integer(-2), Bytes(point.x().unwrap().to_vec())),
            (Integer(-3), Bytes(point.y().unwrap().to_vec())),
        ]
        .into());
        let mut auth = self.rp_hash.to_vec();
        auth.push(0x45); // UP, UV, AT
        auth.extend([0; 20]); // counter and AAGUID
        auth.extend(32_u16.to_be_bytes());
        auth.extend(self.id);
        auth.extend(serde_cbor_2::to_vec(&cose).unwrap());
        let attestation = Map([
            (Text("fmt".into()), Text("none".into())),
            (Text("authData".into()), Bytes(auth)),
            (Text("attStmt".into()), Map(Default::default())),
        ]
        .into());
        json!({"name":"Laptop","credential":{"id":B64.encode(self.id),"rawId":B64.encode(self.id),"type":"public-key",
            "response":{"clientDataJSON":B64.encode(Self::client_data(options,"create")),
                "attestationObject":B64.encode(serde_cbor_2::to_vec(&attestation).unwrap())},
            "clientExtensionResults":{"credProps":{"rk":true}}}})
    }
    fn assertion(&self, options: &Value, counter: u32, flags: u8) -> Value {
        let client = Self::client_data(options, "get");
        let mut auth = self.rp_hash.to_vec();
        auth.push(flags);
        auth.extend(counter.to_be_bytes());
        let mut signed = auth.clone();
        signed.extend(digest(&client));
        let signature: Signature = self.key.sign(&signed);
        json!({"credential":{"id":B64.encode(self.id),"rawId":B64.encode(self.id),"type":"public-key",
            "response":{"clientDataJSON":B64.encode(client),"authenticatorData":B64.encode(auth),
            "signature":B64.encode(signature.to_der().as_bytes()),"userHandle":self.handle},
            "clientExtensionResults":{}}})
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ceremony_policy_and_expiry(pool: PgPool) {
    let basic = signed_in(&pool, false, false).await;
    let sudo = signed_in(&pool, false, true).await;
    for (method, path) in [
        ("POST", "/user/webauthn/register/start"),
        ("POST", "/user/webauthn/register/finish"),
        ("DELETE", "/user/webauthn/1"),
    ] {
        assert_eq!(
            send(&pool, method, path, None, json!({})).await.status(),
            401
        );
        assert_eq!(
            send(&pool, method, path, Some(&basic), json!({}))
                .await
                .status(),
            403
        );
    }
    assert_eq!(
        send(&pool, "GET", "/user/webauthn", None, json!({}))
            .await
            .status(),
        401
    );
    assert_eq!(
        json_body(send(&pool, "GET", "/user/webauthn", Some(&basic), json!({})).await).await,
        json!([])
    );
    for path in ["/auth/webauthn/login/start", "/auth/webauthn/login/finish"] {
        assert_eq!(
            send(&pool, "POST", path, Some(&basic), json!({"credential":{}}))
                .await
                .status(),
            403
        );
    }
    let (options, session) = start(&pool, REGISTER, Some(&sudo)).await;
    let payload = Device::new(&options).register(&options);
    let mut stranger = signed_in(&pool, false, true).await;
    stranger.cookie.push_str("; ");
    stranger
        .cookie
        .push_str(session.cookie.split(';').next().unwrap());
    assert_eq!(
        send(
            &pool,
            "POST",
            &format!("{REGISTER}/finish"),
            Some(&stranger),
            payload.clone()
        )
        .await
        .status(),
        401
    );
    sqlx::query!("UPDATE webauthn_challenges SET expires_at=now()-interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        send(
            &pool,
            "POST",
            &format!("{REGISTER}/finish"),
            Some(&session),
            payload
        )
        .await
        .status(),
        401
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn resident_key_login_mfa_replay_and_removal(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let user = signed_in(&pool, false, true).await;
    let password = crypto::token().unwrap();
    let hash = crypto::hash_password(password.clone()).await.unwrap();
    let account = sqlx::query!(
        r#"UPDATE users SET password_hash=$1 WHERE id=$2 RETURNING username::text AS "login!""#,
        hash.expose_secret(),
        user.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let (options, registration) = start(&pool, REGISTER, Some(&user)).await;
    assert_eq!(options["authenticatorSelection"]["residentKey"], "required");
    assert_eq!(
        options["authenticatorSelection"]["userVerification"],
        "required"
    );
    let device = Device::new(&options);
    let unrelated_device = Device::new(&options);
    let added = send(
        &pool,
        "POST",
        &format!("{REGISTER}/finish"),
        Some(&registration),
        device.register(&options),
    )
    .await;
    let id = json_body(added).await["id"].as_i64().unwrap();
    let (options, challenge) = start(&pool, LOGIN, None).await;
    let path = format!("{LOGIN}/finish");
    let data = device.assertion(&options, 1, 5);
    let logged = send(&pool, "POST", &path, Some(&challenge), data.clone()).await;
    assert_eq!(json_body(logged).await["user"]["id"], user.user_id);
    assert_eq!(
        send(&pool, "POST", &path, Some(&challenge), data)
            .await
            .status(),
        401
    );
    for (counter, flags) in [(1, 5), (2, 1)] {
        let (options, challenge) = start(&pool, LOGIN, None).await;
        assert_eq!(
            send(
                &pool,
                "POST",
                &path,
                Some(&challenge),
                device.assertion(&options, counter, flags)
            )
            .await
            .status(),
            401
        );
    }
    let (options, challenge) = start(&pool, LOGIN, None).await;
    let mut forged = device.assertion(&options, 2, 5);
    let unrelated = unrelated_device.assertion(&options, 2, 5);
    forged["credential"]["response"]["signature"] =
        unrelated["credential"]["response"]["signature"].clone();
    assert_eq!(
        send(&pool, "POST", &path, Some(&challenge), forged)
            .await
            .status(),
        401
    );
    let password_login = send(
        &pool,
        "POST",
        "/auth/login",
        None,
        json!({"login":account.login,"password":password.expose_secret()}),
    )
    .await;
    let pending = cookies(&password_login, user.user_id);
    assert_eq!(
        json_body(password_login).await["mfa_methods"],
        json!(["webauthn"])
    );
    let (options, challenge) = start(&pool, LOGIN, Some(&pending)).await;
    let verified = send(
        &pool,
        "POST",
        &path,
        Some(&challenge),
        device.assertion(&options, 2, 5),
    )
    .await;
    let owner = cookies(&verified, user.user_id);
    assert_eq!(json_body(verified).await["mfa_required"], false);
    let list = json_body(send(&pool, "GET", "/user/webauthn", Some(&owner), json!({})).await).await;
    assert!(list[0]["last_used_at"].is_string());
    let key_path = format!("/user/webauthn/{id}");
    let stranger = signed_in(&pool, false, true).await;
    assert_eq!(
        send(&pool, "DELETE", &key_path, Some(&stranger), json!({}))
            .await
            .status(),
        404
    );
    assert_eq!(
        send(&pool, "DELETE", &key_path, Some(&owner), json!({}))
            .await
            .status(),
        204
    );
    let (options, challenge) = start(&pool, LOGIN, None).await;
    assert_eq!(
        send(
            &pool,
            "POST",
            &path,
            Some(&challenge),
            device.assertion(&options, 3, 5)
        )
        .await
        .status(),
        401
    );
}
