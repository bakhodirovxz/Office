# Releasing

How a release of the suite is numbered, built, checked and published. Plan: `docs/phase10/PLAN.md` WP1 (owner P10-O6, 2026-12-21).
Nothing is published, pushed or pulled to a registry without the owner's explicit OK for that release.

## 1. One version

- The suite has one version, `MAJOR.MINOR.PATCH` (SemVer), in `brand/brand.toml` `[product].version`. Nothing else is edited by hand.
- It reaches every artifact from there:
  - MSI: `scripts/build-msi.ps1` writes it into `packaging/windows/suite.wxs` (`Package Version`) and the file name. The checked-in
    `suite.wxs` is regenerated in the same commit as a version change. The MSI compares three numeric fields, so **no fourth field**.
    `UpgradeCode` is frozen.
  - APK: `packaging/android/gen-brand.py` reads `[product].version` as `versionName` and `[android].version_code` as `versionCode`;
    `packaging/android/build.sh` passes both to `aapt2`.
  - Images (docserver, converter): the tag is the version (`1.0.0`), and the OCI label `org.opencontainers.image.version` is the same
    value. No `latest` tag, ever. A release names its images **by digest** (`name@sha256:...`) in the notes and in the compose file.
- `cargo xt brand check` (job `brand` of `scripts/ci.sh`) fails when the MSI, the APK build or an image version label disagree with
  `brand.toml`, or when the version is not three numeric fields.
- `[android].version_code` is a single integer that only ever grows: +1 for every APK that leaves the build machine (release
  candidates included), never reused, never lowered. It is independent of the product version.

## 2. Numbering

| Build | Version | Tag |
|---|---|---|
| Release candidate N of 1.0.0 | `0.9.N` (N from 1) | `v0.9.N` |
| The gate release | `1.0.0` | `v1.0.0` |
| Later releases | `1.MINOR.PATCH` | `v1.MINOR.PATCH` |

- MAJOR: a break for integrators or users (the ONLYOFFICE-style document server API, the plugin API major, the on-disk or config
  formats without an automatic migration). MINOR: new features, backward compatible. PATCH: fixes only.
- Release candidates count up in the last field only, so every rc installs over the previous one and `1.0.0` installs over `0.9.N`.
- The plugin API and the plugin manifest keep their own `api` / `api_minor` rules (`docs/plugins.md` section 12); the suite version
  does not change them.
- **Other lines.** The MS Office add-in keeps `addin-vX.Y.Z` tags and the keyboard `keyboard-vX.Y.Z` tags, each with its own version
  and workflow on its own branch (`ms-addin.yml`, `keyboard.yml`). They are not tied to the suite version and are not covered by the
  brand check.

## 3. What a patch release (1.0.x) may change

Only fixes: bugs, security, documentation, translations, fidelity fixes that keep the file format output compatible. It may update
dependencies for a security advisory. It may **not** add or remove a config key, an environment variable, an endpoint, a plugin API
action, a menu or a visible feature; change a default; change a data or file format; or change `UpgradeCode`, the Android
application id or the signing keys. Anything of that kind is a MINOR release (a removal or incompatible change is MAJOR).

## 4. Release checklist

1. Branch from the gate branch, set `[product].version` (and `[android].version_code` for an APK), run `scripts/build-msi.ps1` so
   `suite.wxs` follows, commit.
2. Build everything from a clean tree: web dists, desktop exes, MSI, APK (signed with the owner's offline key), docserver and converter
   images (tag = version, label = version).
3. Run the checks: `scripts/ci.sh full` green, `cargo xt brand check`, the web `sizes` budgets, the gate checks the plan names for
   this release; for an rc, the full gate check.
4. Write `SHA256SUMS` over every release file (MSI, APK, image tarballs, notices) and record the image digests.
5. Sanitize for publication with the publish script (`E:/office-publish/publish.sh`; it removes HRM-specific details). Never push
   by any other route.
6. Owner OK for this exact release (files, notes, digests).
7. Publish: tag `vX.Y.Z`, GitHub Release with the files and `SHA256SUMS`, images to the registry the owner chose (P10-O2) pushed by
   digest. Release notes carry the known limitations.
8. Record the release in `docs/STATUS.md`.
