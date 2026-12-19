# Static package repositories

On an Ubuntu 24.04 release VM, install `apt-utils`, `gnupg`, `rpm` and
`createrepo-c`. Run `distribution/repository/test.sh` with a disposable home
or on the build VM. The test uses a temporary signing key and isolated package
databases. When run as root in a disposable VM with `dnf` available, it also
installs and upgrades a fixture package in a temporary DNF install root. Set `APT_ONLY=1` to skip the RPM tests.

For a release, use a dedicated OpenPGP key with an RSA signing key or subkey.
Keep its secret material outside the workspace and web server. Make the key
available to the build user through GnuPG and unlock it with the agent before
signing. Pass the full 40-character primary fingerprint.

```sh
distribution/repository/build.sh packages staging "$PRIMARY_FINGERPRINT"
```

Place the current build and any previous releases to retain directly in
`packages/`. Copy previously published RPMs from the **signed** snapshot.
Keep package filenames and contents immutable and increase the version for
every change. Use fresh staging paths. This script never uploads anything.

* `apt/` is a flat APT repository (suite `./`, no components) for amd64.
  The signed Release metadata authenticates Packages and its package hashes.
* `rpm/` is produced when x86_64 RPMs are present. Both the individual
  RPMs and `repodata/repomd.xml` are signed.
* `waypoint.asc` is the public key. Distribute its fingerprint independently
  and scope trust to these repositories.

Publish the completed snapshot atomically when possible. Otherwise upload
package files first, then indexes, then signed metadata. Avoid long cache
lifetimes for mutable indexes and signatures. Keep older packages available
for clients with cached metadata. The release process needs no repository
server beyond static HTTPS hosting.
