# Waypoint releases

Build on a dedicated x86-64 Ubuntu 24.04 VM. Reuse an existing machine and turn the VM off between builds. Nothing in this directory uploads, changes DNS, provisions infrastructure or submits to WinGet. Only the staged site is intended to leave the build VM. Keep the source checkout, developer vault, signing secrets and test keys private.

## Planned domain

Use `waypointtools.com` as the product domain. After registration and HTTPS setup, the proposed single release origin is `https://downloads.waypointtools.com` for installers, package repositories and the update feed. Keep local builds offline until that origin is ready. If acquired, `usewaypoint.dev` can redirect visitors to the primary website over HTTPS.

## Build locally

Run `sudo bash distribution/setup-vm.sh` once on the fresh VM. Install rustup for the build user, let the project toolchain file select Rust, and use Go 1.27.5 for the newer desktop helpers. Windows cross-builds also need `rustup target add x86_64-pc-windows-gnu`. Build as a normal user. Use Python 3.11 or newer and a clean checkout of the release commit.

From the checkout containing the release scripts, choose the source directory and use fresh output paths. The 0.3.x checkout has the portable desktop builder. For 0.1.0 use its source directory and omit `--windows`. Put the user-facing changelog in `distribution/notes/VERSION.txt` before building, matching the version in Cargo.toml.

```bash
unset WAYPOINT_RELEASE_URL
distribution/build.sh . target/build-0.3.33 --windows
distribution/stage-local.sh target/build-0.3.33 target/site-0.3.33
```

Open `target/site-0.3.33/index.html` to inspect the result. The direct installers are usable locally. The bootstrap URL is intentionally reserved under .invalid. Local staging creates a temporary 30-day test key and deletes its secret afterwards. Do not reuse this key for production. The Windows setup is unsigned. Linux packages built on this VM require glibc 2.39 or newer. The tested installation target is Ubuntu 24.04 x86-64.

Builds exclude the development vault with `--no-default-features`. The newer builder creates the matching Go helpers before compiling the desktop and checks their embedded hashes. Keep packaged binaries unchanged. The package installs a launcher and preserves the helper locations. The desktop uses the system keyring for supported features. MIT applies to Waypoint code. Third-party files keep their own terms, including Wintun and the vendored libraries.

The portable archive includes `dependencies.json` with compiler versions, input lockfile digests, dependency labels and hashes of available notice texts. Review entries with empty notice lists against the upstream package before releasing. This is an inventory of available notices, not a license approval. Standard ZIP and tar archives normalize timestamps and permissions. Toolchain output, signatures and compact 7z archives can still differ.

## Updates

The 0.3.x client checks the configured HTTPS site at startup and every six hours while running. Settings offers a manual check, a badge, full plain-text release notes, a six-hour reminder delay and a link to the configured download page. A local build without a site skips the check. The feed cannot select an executable or download URL. The legacy 0.1.0 Linux release reads the system package cache hourly and shows the candidate version, notes and a copyable upgrade command. Cache refresh depends on the OS.

Waypoint never silently installs software. Interactive Windows Setup presents notes before installation. On Linux, users who enrolled with install.sh can review the notes and use their normal updater. A direct DEB or RPM does not enroll a machine. For a standalone installation, select **Open downloads** and install the newer package or extract the archive matching your installation. Existing OS policies, unattended upgrades and silent WinGet commands can bypass in-app review. Nothing in the installer enables unattended upgrades.

## Stage a future release

Choose a stable HTTPS base without a trailing slash, set `WAYPOINT_RELEASE_URL` and `WAYPOINT_RELEASE_FINGERPRINT` (the 40-digit primary OpenPGP fingerprint) **before** building both desktop targets and repeat the build in a fresh directory. Use a persistent OpenPGP signing key outside the checkout as described in [repository/README.md](repository/README.md). For Windows, replace the test installer with the validated signed output described in [windows/README.md](windows/README.md). Use MIT for the WinGet license. Keep the same version, notes and base URL on both platforms.

```bash
python3 distribution/stage.py "$BUILD" "$FRESH_SITE" "$PRIMARY_FINGERPRINT" --previous "$LAST_SITE"
(cd "$FRESH_SITE" && sha256sum -c SHA256SUMS)
```

Staging verifies the previous SHA256SUMS signature against the chosen primary key and compares every file before reusing it. Production Windows setup requires its matching .sha256 file and a valid Authenticode signature checked by osslsigncode. Verify both SHA256SUMS.asc and latest.json.asc with a keyring containing only the independently confirmed release key. The desktop verifies the detached binary signature on the HTTPS feed with GnuPG in a temporary directory before reading release notes. It accepts only the primary fingerprint embedded at build time or a signing subkey under that primary. Install curl and GnuPG, using the standard GnuPG installation under Program Files on Windows. Missing tools, an absent pin or a failed check prevent update announcements. Use a small armored public key. Each downloaded file must fit within 64 KiB.

The client records the highest verified version in release.version in the per-user configuration directory. It rejects signed versions below that value or below the running build. Roll back code by publishing a higher patch version. A fresh profile has no history beyond its installed version. This prevents downgrades, but a replay of the same release can still delay news of a newer one.

Omit `--previous` for the first release. Reuse the prior local site for each later release to preserve package files and historical notes. Bump the version for every change. A rollback should ship a higher version containing the last known good code. Keep Windows and Linux in sync because they share latest.json.

The output is static. Serve it under the same HTTPS base with index.html as the landing page. APT uses apt-ftparchive and signed Release metadata. DNF uses createrepo_c with signed metadata and signed RPMs. No repository daemon is needed. Aptly is an option if multiple suites or snapshot promotion become necessary. Prefer an atomic site switch. On object storage transfer immutable files first, indexes and signatures next, and latest.json last. Revalidate mutable files and preserve the original package bytes. Provide the signing fingerprint via a second trusted channel. Verify the hosted downloads, signature checks and upgrade path before announcing a release.

## Verification

Run the following inside a disposable Ubuntu environment. The last test actually installs software, so run it on an isolated machine with no existing Waypoint installation and the required runtime packages already present. Use two distinct build directories in ascending version order.

```bash
distribution/tests/installer.sh
python3 distribution/windows/test_build.py
python3 distribution/tests/test_release.py
sudo packaging/test.sh
sudo distribution/repository/test.sh
sudo env WAYPOINT_DISPOSABLE=1 distribution/tests/upgrade.sh "$OLD_BUILD" "$NEW_BUILD"
```

For the optional DNF transaction test, install dnf and run the repository test as root. Test the desktop on live Fedora and Windows machines before claiming platform qualification. Keep the actual Windows setup test separate from manifest schema checks and installer extraction.
