# afr — PocketXterm package repository

`afr` installs extra command-line packages into the local terminal
(companion app `com.pocketxterm.local`, prefix
`/data/data/com.pocketxterm.local/files/usr`). Packages come from a signed
repository served from Cloudflare R2 (`https://pxterm-pkgs.afriyan.my.id/stable/`).

| Crate | Purpose |
|---|---|
| `format/` (`afr-format`) | Index format, ed25519 signatures, version ordering, dependency plans, archive path safety. Shared by the phone client and the publisher. |
| `repo-cli/` (`afr-repo`) | Maintainer CLI: `pack`, `keygen`, `add`, `remove`, `sign`, `verify`. |
| `client/` (`afr`) | Phone client, shipped in the companion APK as `libafr.so`: `update`, `search`, `show`, `install`, `upgrade`, `remove`, `list`. Built by the `afrClient` Gradle task. |

## Trust model

- The phone trusts only public keys compiled into the companion app:
  `keys/stable.pub` (key id `465996d5337bce3a`). The matching secret key is
  held offline by the maintainer.
- `index.json` is accepted only if `index.json.sig` verifies, it is not
  expired (`valid_until`, default 30 days) and not dated in the future.
- Every archive must match the SHA-256 and size in the signed index, and may
  only contain regular files, directories and links that stay inside the
  prefix.
- Published archives are immutable: a changed package needs a new revision.

Write access to the bucket is therefore not enough to ship code to phones.
The signing key must stay offline (never in git, R2 or CI).

## Workflow

```sh
cargo build --release            # in afr/
afr-repo pack  ./tree jq.tar.zst # tree = files relative to the prefix
afr-repo keygen --out afr-signing.key                    # once
afr-repo add   --repo ./stable --name jq --version 1.7.1-1 \
               --license MIT --description "JSON processor" jq.tar.zst
afr-repo sign  --repo ./stable --key afr-signing.key     # valid 30 days
afr-repo verify --repo ./stable --pubkey afr-ed25519:...
```

Upload `stable/pool/` first, then `index.json` and `index.json.sig`.
Never upload `index.draft.json` or the signing key. Re-sign at least monthly
(even without changes) so the index does not expire on phones.

Cache rules on the custom domain: `stable/index.json*` short (about 5 min),
`stable/pool/*` long and immutable.

## Testing on a phone without publishing

Build the companion with `PX_AFR_DEV_KEY=1` (debug builds only) so it also
trusts `keys/dev.pub`, sign a local repository with the matching dev key,
serve it with `python -m http.server 8787`, run `adb reverse tcp:8787
tcp:8787`, then in the local terminal: `AFR_REPO=http://127.0.0.1:8787/ afr update`.
`AFR_REPO` accepts HTTPS, or plain HTTP to 127.0.0.1/localhost only.
Release builds never trust the dev key.
