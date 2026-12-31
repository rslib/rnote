# Packages of rnote

GitHub builds a dmg, an AppImage and a `.tar.gz`, and starts each one before it goes up.

## Make a stable release

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and merge that to `trunk`.
2. Run the Mac benches on that commit with `gh workflow run bench.yml`, because most pull requests do not run them.
   They take about 15 minutes.
3. Tag the merged commit and push the tag:

   ```bash
   git switch trunk && git pull
   git tag -s v0.2.0 -m "rnote 0.2.0"
   git push origin v0.2.0
   ```

4. Wait for the `release` workflow, which takes about 25 minutes, and read the notes that GitHub wrote.

The workflow stops when the tag is not the version in `Cargo.toml`, or when its commit is not on `trunk`.
Then delete the tag with `git push --delete origin v0.2.0` and `git tag -d v0.2.0`.
A wrong tag that stays with a higher number keeps later releases from the Stable channel.
A version with a dash, such as `v1.0.0-beta.1`, becomes a prerelease, which the Stable channel does not offer.

## Nightly

The `nightly` workflow runs each night and makes nothing when nothing changed.
Each build gets a release of its own, such as `nightly-2026-12-31-e07fd95`, and the last 7 stay.
The release `nightly` has the same files as the newest one, so its link never changes.
To get one now:

```bash
gh workflow run nightly.yml
```

It also runs the Mac benches of `bench.yml`, after the packages.
A slow bench turns the run red, but the packages are up, and the benches run again each night until they pass.

## How rnote knows that a newer one is ready

`release.sh` writes one line of JSON about a commit.
It goes into the programs through `RNOTE_RELEASE`, and beside the packages as `latest.json`.
rnote compares the `time` of the two, which is the time of the commit.
rnote then gets `SHA256SUMS`, finds the package for its computer by the end of its name and checks the sum of it.
So a new name for a package must keep its end, such as `-macos-arm64.dmg`.
A build with no `RNOTE_RELEASE`, such as one of a Linux distribution, never looks.
