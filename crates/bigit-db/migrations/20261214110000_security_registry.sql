-- Security review fixes for the container registry (DECISIONS.md, "Security review fixes:
-- registry, import, operations").

-- REG-2: an upload lease is identified, so only its holder can extend it, record the
-- size it wrote or finish the upload. A request whose lease ran out can no longer
-- overwrite what the next holder recorded.
ALTER TABLE registry_uploads ADD COLUMN lease_id text CHECK (lease_id ~ '^[0-9a-f]{32}$');

-- REG-1: `supply_chain` (exempt from require_signed_images and from scanning) used to
-- trust the manifest's artifactType. It is now judged by content only: every layer is a
-- signature, attestation or SBOM document and the config does not select a runtime
-- (cosign.rs, is_supply_chain_artifact). Manifests stored under the old rule that fail
-- the new one lose the exemption, get their signatures checked and are queued for a scan.
WITH demoted AS (
SELECT m.repository_id, m.digest, m.media_type, m.config_media_type
FROM registry_manifests m
WHERE m.supply_chain AND NOT (
    m.media_type IN ('application/vnd.oci.image.manifest.v1+json',
                     'application/vnd.docker.distribution.manifest.v2+json')
    AND m.config_media_type IS NOT NULL
    AND (m.config_media_type IN ('application/vnd.oci.empty.v1+json',
                                 'application/vnd.oci.image.config.v1+json',
                                 'application/vnd.docker.container.image.v1+json')
         OR m.config_media_type LIKE 'application/vnd.dev.cosign.%'
         OR m.config_media_type LIKE 'application/vnd.in-toto%')
    AND EXISTS (SELECT 1 FROM registry_manifest_references r
                WHERE r.repository_id = m.repository_id AND r.manifest_digest = m.digest
                  AND r.kind = 'layer')
    AND NOT EXISTS (
        SELECT 1 FROM registry_manifest_references r
        WHERE r.repository_id = m.repository_id AND r.manifest_digest = m.digest
          AND r.kind = 'layer'
          AND NOT (
              btrim(split_part(r.media_type, ';', 1)) IN (
                  'application/vnd.dev.cosign.simplesigning.v1+json',
                  'text/spdx', 'text/spdx+json', 'text/spdx+xml', 'application/spdx+json',
                  'application/vnd.cyclonedx', 'application/vnd.cyclonedx+json',
                  'application/vnd.cyclonedx+xml', 'application/vnd.syft+json')
              OR btrim(split_part(r.media_type, ';', 1)) LIKE 'application/vnd.dsse.envelope%'
              OR btrim(split_part(r.media_type, ';', 1)) LIKE 'application/vnd.in-toto%'))
)
), updated AS (
UPDATE registry_manifests m SET supply_chain = false, signatures_checked_at = NULL
FROM demoted d
WHERE m.repository_id = d.repository_id AND m.digest = d.digest
RETURNING m.repository_id
)
-- Images are scanned like any other push (indexes are scanned per platform).
INSERT INTO image_scans(repository_id, manifest_digest, status)
SELECT d.repository_id, d.digest,
       CASE WHEN d.config_media_type IN ('application/vnd.oci.image.config.v1+json',
                                         'application/vnd.docker.container.image.v1+json')
            THEN 'pending' ELSE 'unsupported' END
FROM demoted d
WHERE d.media_type IN ('application/vnd.oci.image.manifest.v1+json',
                       'application/vnd.docker.distribution.manifest.v2+json')
ON CONFLICT (repository_id, manifest_digest) DO NOTHING;
