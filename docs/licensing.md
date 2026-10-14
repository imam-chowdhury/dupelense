# Licensing (for the vendor)

DupeLens is proprietary (`docs\LICENSE-AGREEMENT.txt`, shipped as `LICENSE.txt`). The free version removes at most 15 photos per
session; a licence key removes the limit. Decision record: `decisions.md` D-023.

## What is limited and what is not
* Limited: removing photos (all four actions: restorable removal, Recycle Bin, move, delete permanently). Photos that were
  really removed count; skipped/failed ones do not. A session is one run of the program.
* Never limited: scanning, similar pictures, previews, compare, history, **restoring**, "Delete for good" of already removed
  photos, empty-folder clean-up, the demo pictures and the four starter tasks.
* The review dialog refuses a removal that is larger than what is left ("You selected 62 photos but the free version can
  remove only 15 more...") and offers *Enter key...*. The same check runs again when Confirm is pressed.

## How keys work
* A key is a signed token (Ed25519): `DL1-XXXXX-XXXXX-...` (about 180 characters). It contains an id, the licensee name, the
  issue date and an edition number. The program contains only the **public** key (`dupelens-core/src/license.rs`), so it can
  check a key offline, and nobody can create a valid key without your private key.
* Any change to any character, or a key signed by a different private key, is rejected (tested for every character position).
* The key is stored in the program's settings (`%LOCALAPPDATA%\DupeLens\index.db`, setting `license_key`). Users can remove it
  from About ("Remove key from this PC").

## Issuing keys
The tool `dupelens-keygen` is **not** part of the installer or the zip. Build it with `cargo build --release -p dupelens-keygen`
(in `src\`); it is `src\target\release\dupelens-keygen.exe`.

```
dupelens-keygen issue "Customer name"     create a key (prints it and appends it to issued.csv)
dupelens-keygen check <key>               verify a key
dupelens-keygen list                      show issued.csv
dupelens-keygen init                      one-time: create the key pair (already done; it refuses to overwrite)
```

Files live in `%USERPROFILE%\DupeLens-Keys\` (outside the repository):
* `private.key` - **secret**. Back it up in two safe places. If it is lost you can no longer create keys that existing
  programs accept (the only fix would be a new key pair and a new release, and re-issuing every key). If it leaks, anyone can
  create keys: replace the key pair and ship a new release.
* `public.key` - the public half (already built into the program).
* `issued.csv` - id, date, name and the key text of every key you issued. This is your customer list and revocation record.

## Revoking a key
Put the key's id (16 hex characters, shown in `issued.csv` and on the About page) into `REVOKED` in
`dupelens-core/src/license.rs` and ship a new version. Offline keys cannot be switched off remotely; people who never update
keep working. Changing the `REVOKED` list is the only revocation mechanism.

## Honest limits of this protection
* A native program can always be patched by a determined person. The signature stops casual sharing of *forged* keys and
  keygens (nobody can make a valid key without your private key), but it cannot stop someone from editing the program file
  itself or from passing a genuine key to friends. Keys carry the licensee's name, which discourages sharing; real
  per-PC activation would need an online licence server (not built; automatebd.xyz would have to host it).
* "Per session" resets when the program is restarted, exactly as the free-version banner you asked for says. A stronger free
  tier (for example 15 removals per day, remembered on disk) is a small change if you want it.
* `BUY_URL` (`dupelens-app/src/licensing.rs`) points to https://automatebd.xyz; change it to the real buy page.
* Code-sign the installer before selling it (see `installation.md`), otherwise Windows shows an "unknown publisher" warning.
* The agreement text is a sensible starting point, not legal advice. Have it checked, and add the governing law and
  jurisdiction you want, before selling.
