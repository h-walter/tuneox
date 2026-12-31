# Updating and releasing TuneOx

No release has been published yet, so today everyone builds from source ([README](../README.md#install-from-source)).

Two paths: one for us (repo → the app on our own Mac, one command) and one for
everyone else (a `.dmg` they download and drag into Applications, like rekordbox).

## Sync your installed app with the repo

After a change is merged (or to try a branch you have checked out):

```bash
scripts/update-app.sh              # git pull --ff-only, rebuild, install to /Applications
scripts/update-app.sh --no-pull    # build and install the current checkout as is
```

It quits TuneOx if it's running, replaces `/Applications/TuneOx.app`, installs the
`tuneox` CLI with `cargo install`, and prints the commit it built. The first build
takes several minutes; later ones reuse `target/` and are much faster. It needs
`bun`, the Rust toolchain, `cmake` and, for rekordbox import and OneLibrary export, `.keys.env`
(see [CONTRIBUTING.md](../CONTRIBUTING.md)).

To pull upstream changes into the fork first:

```bash
git fetch upstream && git merge --ff-only upstream/main && git push
```

## Publish a release (installer for people without GitHub or a terminal)

1. Bump `version` in `apps/desktop/src-tauri/tauri.conf.json` (and `apps/desktop/package.json`, and `[workspace.package]` in the root `Cargo.toml`, which `tuneox --version` prints) and merge that.
2. Tag the merge commit and push the tag:

   ```bash
   git tag v0.2.0 && git push origin v0.2.0
   ```

3. The **Release** workflow (`.github/workflows/release.yml`) builds a universal
   (Apple Silicon + Intel) `TuneOx_<version>_universal.dmg` and attaches it to a
   **draft** GitHub Release. Download it, try it, then press Publish.
4. Send people the release page link. They open the `.dmg` and drag TuneOx into Applications.

### Signing, and what users see without it

| Secrets set | What users see on first launch |
| --- | --- |
| none (default) | "Apple could not verify TuneOx…". They open **System Settings → Privacy & Security**, scroll down, click **Open Anyway**, once. |
| Apple Developer ID + notarization | Opens normally, like rekordbox. |

Signing needs an Apple Developer Program membership. Add these repository
secrets and the workflow picks them up automatically:

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE` | the "Developer ID Application" certificate exported as .p12, then `base64 -i cert.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | the .p12 export password |
| `APPLE_SIGNING_IDENTITY` | e.g. `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Apple ID, an app-specific password, and the team ID, for notarization |

### rekordbox keys in released builds

Release builds include the keys: the workflow reads
`TUNEOX_MASTERDB_KEY` / `TUNEOX_ONELIBRARY_KEY` from repository secrets, like CI.
The secrets live in whichever repo runs the release, so a fork needs its own copies.
Without them the release still builds, but import reports that the keys are missing and exports leave out OneLibrary.

## Not built yet

- **Auto-update** inside the app (Tauri's updater plugin reading `latest.json`
  from the GitHub Release). Needs an updater signing key pair: the public key
  goes in `tauri.conf.json`, the private key in a `TAURI_SIGNING_PRIVATE_KEY`
  secret. Until then, users download each new `.dmg`.
- **Windows/Linux installers.** Tauri can build `.msi`/`.exe` and `.AppImage`/`.deb`, but
  CI only tests macOS today; add a matrix entry once the app is tested there.
