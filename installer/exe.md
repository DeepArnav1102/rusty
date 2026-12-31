# Rusty installation wizard — implementation plan

## Goal

Share one download page with separate Windows, macOS and Linux installers. A user downloads the appropriate file, opens it, accepts the terms and clicks through setup. Installation requires no terminal commands, source checkout, Rust toolchain or compiler. Rusty remains a command-line program with its existing terminal interface. No desktop app, project picker or changes to Rusty's interface are planned.

## 1. Prepare the release

- Confirm distribution and end-user rights with the copyright holders. The current [license](../LICENSE) requires prior written permission. A checkbox alone cannot grant that permission. Obtain approved installer terms before public release.
- Start with Windows x64, macOS Apple silicon and Intel, and Ubuntu Desktop x86-64 LTS. Record the oldest tested OS versions on the download page. Expand Linux support as additional desktops and distributions pass testing.
- On native build runners, build the root crate with `cargo build --release --locked --bins` and default features enabled. Build the standalone `kg` binary separately from `kg/Cargo.toml` using its lockfile. Stage `rusty`, `rty` and `kg` (with `.exe` on Windows), approved terms and required third-party notices. Check for missing runtime libraries on clean machines.
- Read the version from Cargo metadata. Keep separate staging directories for each OS and architecture. Bundle all required files so setup works offline after download.

## 2. Implement the installation flow

| Step | What the user sees |
| --- | --- |
| Welcome | Rusty logo, version, supported system and **Next**. |
| License | Scrollable terms and an initially unchecked **I accept the license agreement** checkbox. Enable **Next** only after acceptance. On macOS use the native **Agree / Disagree** prompt. |
| Destination | Show where the tools will be installed, disk space needed and how they will become available on PATH. Use platform defaults. |
| Ready | Summarize changes, including any upgrade. Offer **Back**, **Install** and **Cancel**. |
| Installing | Show progress. Use the OS authorization prompt when needed. Restore the previous installation if setup fails. |
| Finish | Confirm the installed version and explain that existing terminal windows may need reopening. Provide **Finish** or **Close**. |

Use native page names and ordering where the operating system controls them. Never open a terminal during setup, start Rusty automatically, initialize a repository or modify project files.

## 3. Build each installer

### Windows — `Rusty-Setup-<version>-x64.exe`

- Create `installer/windows/Rusty.iss` using Inno Setup. Use a stable `AppId`, modern wizard pages and a custom acceptance checkbox in place of the default license radio buttons.
- Default to a per-user install under `%LOCALAPPDATA%\Programs\Rusty\bin` without administrator privileges. Offer an enabled-by-default **Add Rusty to PATH** option.
- Preserve existing user PATH entries, avoid duplicates and broadcast the environment change. Register the uninstaller in **Settings → Apps**. Remove only PATH entries created by setup.
- Sign and timestamp the binaries, uninstaller and final setup executable with Authenticode.

### macOS — `Rusty-<version>-<arch>.pkg`

- Create `installer/macos/Distribution.xml`, localized welcome/license/conclusion resources and package scripts. Use `pkgbuild` and `productbuild` to open Apple's standard Installer wizard on double-click.
- Install versioned binaries under `/usr/local/lib/rusty/` and expose them through managed links in `/usr/local/bin`. Explain the administrator prompt. Check for conflicting links before making changes.
- Provide a separate signed **Uninstall Rusty.pkg** with confirmation and ownership checks. Sign executables with Developer ID Application, packages with Developer ID Installer, then notarize, staple and verify both packages.

### Linux — `Rusty-Setup-<version>-amd64.deb`

- Use a Debian package containing a small, installer-only GTK wizard. Opening the download in a graphical package manager installs **Rusty Setup**. The user then opens **Rusty Setup** from the applications menu to accept the terms and install Rusty. Explain these two steps on the download page. A standard package manager alone cannot guarantee a license checkbox or custom wizard pages.
- Bundle the payload in the setup package. Target desktops with the required GTK runtime and graphical package installer already available. Verify offline installation on each supported image. Keep package maintainer scripts noninteractive.
- Have the wizard install per user under `~/.local/share/rusty/versions/<version>` and create managed links in `~/.local/bin`. Check PATH and offer a disclosed, reversible profile update if necessary. Explain when signing out and back in is required.
- On subsequent launches offer **Upgrade**, **Repair** and **Remove Rusty**. Explain that removing the setup package through the software center removes the wizard separately. Test both removal orders and allow reinstalling the wizard to manage an existing installation.

## 4. Handle upgrades and failures

- Track installer-owned files, links and PATH changes. Detect existing Cargo installs and unrelated tools with matching names, especially `kg`. Report conflicts before installation and never silently replace them.
- Stage and verify new files before switching versions. Preserve the previous version until checks pass. Test rollback for interrupted copies, insufficient space and denied permissions. Keep a readable error log and offer retry or cancellation.
- Run installed tools by absolute path in the background to verify `rusty --version`, `rty --version`, `rusty graph --help` and `kg --help`. Verify PATH separately in a fresh login session during release testing.
- Preserve repositories, `.rusty/` data and user configuration during upgrades, repairs and removal.

## 5. Organize implementation and publishing

```text
installer/
  exe.md           This plan
  common/          Approved terms, notices, branding and payload manifest
  windows/         Inno Setup definition and signing scripts
  macos/           Package definitions, resources and scripts
  linux/           GTK setup wizard and Debian packaging
  tests/           Installation, upgrade and removal checks
  site/            Static download page
```

1. Prototype Windows first. Validate the entire wizard on a clean PC, then implement macOS and Linux against the same payload manifest.
2. Add `.github/workflows/installers.yml` for native builds, packaging and testing. Restrict signing credentials to approved release jobs. Keep generated installers out of source control.
3. Publish signed artifacts, SHA-256 checksums and detached Linux signatures to a draft GitHub Release. Verify downloaded artifacts before publishing.
4. Host `installer/site/` on GitHub Pages. Share its stable URL. Show clearly labeled OS and processor options, file sizes, supported versions and click-by-click instructions. Suggest a platform automatically while keeping every download selectable. Update links only after release checks pass.

## Release acceptance checklist

- [ ] A first-time user completes setup from the shared link on each advertised platform without typing a command or installing developer tools.
- [ ] Declining the terms or cancelling before installation leaves Rusty uninstalled.
- [ ] A clean installation passes all tool checks and a fresh terminal resolves the expected binaries.
- [ ] Test upgrades, repeat installs, conflicting binaries, paths containing spaces and Unicode, offline setup, failed installation and removal.
- [ ] Verify signatures and normal OS security prompts using browser downloads. Never require disabling system security.
- [ ] Uninstall leaves existing repositories, unrelated executables and pre-existing PATH entries intact.
