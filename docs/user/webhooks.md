# Webhooks

A webhook sends an HTTP `POST` with a JSON body to a URL of your choice when something happens in a project, for example a push, a new merge request or a finished pipeline. Payloads are shaped like GitLab's, so most existing integrations work.

## Project and group webhooks

| Webhook | Fires for | Managed by |
|---|---|---|
| Project webhook | Events of one project | project Maintainer |
| Group webhook | Events of every project in the group and its subgroups | group Owner |

A project or group can have at most 100 webhooks. Writes on an archived project are refused. Creating, editing and deleting a webhook is recorded in the audit log.

## Create a webhook

Webhooks are managed in the project's (or group's) webhook settings, or with the API.

Each webhook has:

- **URL**: where BiGit sends events. See [URL restrictions](#url-restrictions).
- **Secret token**: 8 to 256 characters, required. BiGit uses it to sign every request. You cannot read it back after saving.
- **Name** and **description** (optional).
- **Events**: the events to send (see [Events](#events)).
- **Branch filter** for push events: a wildcard pattern (the default, for example `release/*`), a regular expression, or all branches.
- **Active**: turn the webhook off without deleting it.

With the API (personal access token with `api`):

```bash
curl --fail --request POST --header "Authorization: Bearer <your-token>" \
     --header "Content-Type: application/json" \
     --data '{"url": "https://hooks.example.com/bigit", "token": "<your-secret>", "push_events": true, "merge_requests_events": true, "pipeline_events": true}' \
     https://bigit.example.com/api/v1/projects/<project-id>/hooks
```

Use `/api/v1/groups/<group-id>/hooks` for a group webhook.

## Events

| Event setting | `X-BiGit-Event` header | `object_kind` | Sent when |
|---|---|---|---|
| `push_events` (on by default) | `Push Hook` | `push` | Commits are pushed to a branch (up to 20 commits listed, oldest first, with added, modified and removed files, and `total_commits_count`) |
| `tag_push_events` | `Tag Push Hook` | `tag_push` | A tag is created or deleted |
| `issues_events` | `Issue Hook` | `issue` | An issue is opened, closed, reopened or updated |
| `confidential_issues_events` | `Confidential Issue Hook` | `issue` | The same, for confidential issues |
| `merge_requests_events` | `Merge Request Hook` | `merge_request` | A merge request is opened, closed, reopened, updated, approved, unapproved or merged |
| `note_events` | `Note Hook` | `note` | A comment is added to an issue or merge request |
| `confidential_note_events` | `Confidential Note Hook` | `note` | A comment is added to a confidential issue |
| `pipeline_events` | `Pipeline Hook` | `pipeline` | A pipeline's status changes |
| `job_events` | `Job Hook` | `build` | A job's status changes |

- Confidential issues and their comments raise only the confidential events, so an endpoint that should not see them can leave those events off.
- The branch filter applies to push events only.
- Issue and merge request updates carry `action` and a `changes` object with the previous and current value of each changed field.
- Registry, package, wiki, release and member events are not sent.

## Payload

The body is JSON close to GitLab's format: `object_kind`, `user`, `project`, `object_attributes` and `changes` for issue and merge request events, and the GitLab push fields for pushes. User email addresses are always `[REDACTED]`.

A push payload, with the `project` object and the `commits` list left empty to keep it short:

```json
{
  "object_kind": "push",
  "event_name": "push",
  "before": "95790bf891e76fee5e1747ab589903a6a1f80f22",
  "after": "da1560886d4f094c3e6c9ef40349f7d38b5d27d7",
  "ref": "refs/heads/main",
  "ref_protected": true,
  "checkout_sha": "da1560886d4f094c3e6c9ef40349f7d38b5d27d7",
  "user_id": 4,
  "user_name": "Jane Doe",
  "user_username": "jane",
  "user_email": "[REDACTED]",
  "project_id": 15,
  "project": {},
  "commits": [],
  "total_commits_count": 1
}
```

## Request headers

| Header | Value |
|---|---|
| `Content-Type` | `application/json` |
| `User-Agent` | `BiGit-Webhook/<version>` |
| `X-BiGit-Event` | The event name, for example `Push Hook` |
| `X-BiGit-Delivery` | A UUID for the event. It stays the same for every retry and redelivery, so use it to ignore duplicates. |
| `X-BiGit-Webhook-Id` | The webhook's ID |
| `X-BiGit-Timestamp` | Unix time (seconds) of this attempt |
| `X-BiGit-Signature` | `sha256=<hex HMAC-SHA256 of the raw body with the secret token>` |
| `X-BiGit-Signature-V2` | `t=<timestamp>,sha256=<hex HMAC-SHA256 of "<timestamp>.<delivery UUID>.<raw body>">` |

BiGit never sends the secret token itself (GitLab's `X-Gitlab-Token` header does not exist here).

## Verify the signature

Verify every request before you trust it:

1. Read the raw request body exactly as received, before parsing the JSON.
2. Prefer `X-BiGit-Signature-V2`. Take `t` and the `sha256` value from it.
3. Reject the request if `t` is more than five minutes away from your clock. This stops replays.
4. Compute HMAC-SHA256 with your secret token over `<t>.<X-BiGit-Delivery>.<raw body>` and compare the hex result with the `sha256` value in constant time.
5. Optionally, remember handled `X-BiGit-Delivery` values to drop duplicates.

With `openssl`, where `body.json` holds the raw body:

```bash
SECRET='<your-secret>'
T='1718000000'                                   # t= from X-BiGit-Signature-V2
DELIVERY='3f1c2a9e-5b8d-4c1e-9f0a-2d7e6b4c8a11'   # X-BiGit-Delivery

# V2 signature
{ printf '%s.%s.' "$T" "$DELIVERY"; cat body.json; } \
  | openssl dgst -sha256 -hmac "$SECRET" | awk '{print $NF}'

# V1 signature (X-BiGit-Signature without the "sha256=" prefix)
openssl dgst -sha256 -hmac "$SECRET" < body.json | awk '{print $NF}'
```

In Python:

```python
import hashlib
import hmac
import time


def verify(secret: bytes, body: bytes, headers) -> bool:
    fields = dict(part.split("=", 1) for part in headers["X-BiGit-Signature-V2"].split(","))
    timestamp = fields["t"]
    if abs(time.time() - int(timestamp)) > 300:
        return False
    message = timestamp.encode() + b"." + headers["X-BiGit-Delivery"].encode() + b"." + body
    expected = hmac.new(secret, message, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, fields["sha256"])
```

## Delivery and retries

- BiGit waits at most 5 seconds to connect and 10 seconds for the whole request, and follows at most 5 redirects (each is checked again against the [URL restrictions](#url-restrictions)). TLS certificates are always verified.
- Any `2xx` answer is a success.
- Timeouts, DNS, connection, TLS and protocol errors, `408`, `429` and `5xx` answers are retried 3 times: after 1 minute, 10 minutes and 1 hour. Other `4xx` answers and blocked destinations are not retried.
- A webhook gets at most 120 deliveries per minute; the rest are retried later. Bodies over 4 MiB are not sent.
- After 4 failed deliveries in a row the webhook is paused for 1 minute, and the pause doubles with each further failure, up to 1 day. After 40 failures in a row it is disabled until you save it again. Saving the webhook or a successful test resets the count.

The webhook shows its state: `executable`, `temporarily_disabled` (with the time it resumes) or `disabled`, and the number of recent failures.

## Delivery log and redelivery

Each delivery attempt is logged for 7 days, newest first. A log entry shows:

- the event, the trigger (`event`, `retry`, `redelivery` or `test`), the attempt number and the status (`pending`, `succeeded` or `failed`),
- the response status, the duration and an error class such as `timeout`, `dns`, `tls`, `blocked` or `http_status`,
- in the details, the request headers (signatures hidden), the exact request body, the response headers and the first 16 KiB of the response body. For a receiver that BiGit reaches only through the administrator's outbound allowlist (an internal service), the response body is not stored and only the content type, length and date headers are kept: check the receiver's own logs.

To send a logged delivery again, redeliver it. The redelivery has the same body and the same `X-BiGit-Delivery` UUID.

```bash
curl --fail --request POST --header "Authorization: Bearer <your-token>" \
  https://bigit.example.com/api/v1/projects/<project-id>/hooks/<hook-id>/deliveries/<delivery-id>/redeliver
```

## Test a webhook

A test sends a real payload built from the newest matching object, for example the head of the default branch for a push test. Tests are sent even to paused or inactive webhooks, and a failed test does not count as a failure.

```bash
curl --fail --request POST --header "Authorization: Bearer <your-token>" \
  https://bigit.example.com/api/v1/projects/<project-id>/hooks/<hook-id>/test/push_events
```

Use any event setting name instead of `push_events`. A test answers 400 when there is nothing to send, for example `note_events` in a project without comments. Tests and redeliveries together are limited to 60 per user per hour.

## URL restrictions

To protect your network, BiGit refuses webhook URLs that point to internal systems:

- the URL must be `https` (plain `http` only for allowlisted destinations),
- no user name or password in the URL, at most 2048 characters,
- no loopback, private, link-local (including cloud metadata addresses), carrier-grade NAT, multicast or reserved addresses,
- no `localhost`, `*.localhost` or single-label host names,
- no ports below 1024 other than 80 and 443.

Host names are resolved and checked at every delivery, not only when you save the webhook, so changing DNS later does not get around the check. A refused delivery is logged as `blocked`.

To send webhooks to an internal service, ask your administrator to add it to the outbound request allowlist. An allowlisted destination may use plain `http` and any port.
