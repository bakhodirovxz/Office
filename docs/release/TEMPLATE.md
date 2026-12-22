# Hoshiya X.Y.Z release notes

> Copy this file to `docs/release/X.Y.Z.md`, fill every section, delete the guidance lines (in italics) and keep the draft banner
> until the owner has approved this exact release (`RELEASING.md` section 4, step 6). Write for a person deciding whether to install
> or upgrade. State a number only if a repository document gives it, and name that document in the line.

**Status: DRAFT, not released.** *Replace with "Released YYYY-MM-DD" after the owner's OK and the publish.*

## Summary

*Two or three sentences: what this release is for and who should upgrade.*

## What is new

*Grouped by what the reader uses: Documents, Spreadsheets, Presentations, PDF, document server, Windows, Android, plugins. One line
per change, in plain words. Link the document that holds the evidence.*

## Behaviour changes

*Anything that works differently for someone who already uses the product, including defaults and refusals. Say what to do about it.
A PATCH release has none (`RELEASING.md` section 3).*

## Known limitations

*What does not work or is not proven, in terms a user understands, each with the way round it if there is one. Take them from the
gate reviews and from the rows of the security review that are marked "release notes". Do not hide an open item to make the list
shorter.*

## Upgrade notes

*From which versions the upgrade works, what is kept, what the operator must change (configuration keys, environment variables,
images), and how to go back.*

## Downloads and checksums

| File | Version | What it is |
|---|---|---|

*Every file, with its `SHA256SUMS` line. Images by digest (`name@sha256:...`), never by tag alone. How to check:
`sha256sum -c SHA256SUMS` (Linux), `Get-FileHash <file> -Algorithm SHA256` (Windows).*

## Signing status

*For each file: signed (by whom) or unsigned. See `CODE-SIGNING-POLICY.md`. State what Windows shows for an unsigned file.*

## Licences

*Where the notices are: `NOTICE`, `LICENSE-MIT`, `LICENSE-APACHE` and `THIRD-PARTY-NOTICES.txt` in the MSI (`licenses\`), in the
images (`/app/licenses`) and in the APK (`assets/licenses/`).*
