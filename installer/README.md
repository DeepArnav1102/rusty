# Building Rusty Setup

Run `python installer/build.py` at the repository root on each native build host with Python 3.11+, stable Rust and the platform C toolchain. Output and checksums are in `target/setup/out/`. The build recreates `target/setup/`. Use `--stage-only` only with freshly built release binaries in both target directories.

The **Native installers** Actions workflow builds unsigned test artifacts on pushes to `testing`, on `v*` tags, or by manual dispatch once the workflow is on the default branch. It does not publish them. Test each artifact in an isolated desktop VM using [the checklist](exe.md). Do not publish unsigned test builds.

- **Windows x64:** Install Inno Setup 6. For signing, set `WINDOWS_SIGN` to a SignTool command with certificate selection, SHA-256 and timestamp options, without the final filename. Remove via Installed Apps.
- **macOS:** Build on each architecture with Xcode tools. Set `APPLICATION_IDENTITY`, `INSTALLER_IDENTITY` and `NOTARY_PROFILE` to the corresponding Developer ID identities and stored notarytool profile. The separate uninstall package removes the managed commands system-wide.
- **Ubuntu Desktop 24.04 x86-64:** Build on Ubuntu 24.04 with GNU tar and binutils. Set `GPG_KEY` to the signing key fingerprint. Run `python installer/linux/test_setup.py` after packaging. The .deb installs the GTK wizard system-wide. Each user opens Rusty Setup from Applications to install, repair, upgrade or remove the commands. Remove the wizard last via App Center. Offline setup requires the declared GTK and Python packages to be present.

After distribution approval, signing and VM tests, attach all native outputs to the same GitHub release. To host the download page at the repository's GitHub Pages URL, choose GitHub Actions as the Pages source and dispatch **Publish installer download page**. This replaces the repository's Pages site; use separate static hosting for `installer/site/` if the repository already hosts another site. The page lists matching assets from the latest public release. The current license requires prior written permission even after clicking acceptance.
