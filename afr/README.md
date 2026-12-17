# afr — PocketXterm package repository

`afr` installs extra command-line packages into the local terminal
(companion app `com.pocketxterm.local`, prefix
`/data/data/com.pocketxterm.local/files/usr`). Packages come from a signed
repository served from Cloudflare R2 (`https://pxterm-pkgs.afriyan.my.id/stable/`).

| Crate | Purpose |
|---|---|
| `format/` (`afr-format`) | Index format, ed25519 signatures, version ordering, dependency plans, archive path safety. Shared by the phone client and the publisher. |
| `client/` (`afr`) | Phone client, shipped in the companion APK as `libafr.so`: `update`, `search`, `show`, `install`, `upgrade`, `remove`, `list`. Built by the `afrClient` Gradle task. |

## Trust model

- The phone trusts only public keys compiled into the companion app:
  `keys/stable.pub` (key id `465996d5337bce3a`). The matching secret key is
  held offline by the maintainer.
- `index.json` is accepted only if `index.json.sig` verifies, it is not
  expired (`valid_until`, default 30 days) and not dated in the future.
- Every archive must match the SHA-256 and size in the signed index, and may
  only contain regular files, directories and links that stay inside the
  prefix: no path twice, nothing below a symlink of the same archive, hard
  links only to an earlier regular file, at most 100 000 entries, modes
  limited to 0755. `afr-format`'s `archive::read_archive` applies these
  rules for both the phone and the publisher.
- Published archives are immutable: a changed package needs a new revision.

Write access to the bucket is therefore not enough to ship code to phones.
The signing key must stay offline (never in git, R2 or CI).

## Publishing

Package recipes and the maintainer CLI `afr-repo` (`pack`, `keygen`, `add`,
`sign`, `verify`, `publish` to R2) live in the separate
`pocketxterm-packages` repository, checked out next to this one. `afr-repo`
depends on `format/` by path, so a format change here is picked up by the
publisher on its next build; run its tests after changing `format/`.

Never upload `index.draft.json` or the signing key. Re-sign at least monthly
(even without changes) so the index does not expire on phones.

## Testing on a phone without publishing

Build the companion with `PX_AFR_DEV_KEY=1` (debug builds only) so it also
trusts `keys/dev.pub`, sign a local repository with the matching dev key,
serve it with `python -m http.server 8787`, run `adb reverse tcp:8787
tcp:8787`, then in the local terminal: `AFR_REPO=http://127.0.0.1:8787/ afr update`.
`AFR_REPO` accepts HTTPS, or plain HTTP to 127.0.0.1/localhost only.
Release builds never trust the dev key.
