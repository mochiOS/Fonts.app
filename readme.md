# Fonts

Native AppCore / ViewKit font manager for mochiOS. Uses the existing omochi
controls, VK Symbols and the unchanged `docs/resources/appicons/Fonts.app.png`.
The standard language is English; Japanese is available as a preview specimen.

## Build and preview

- `mmake fonts-app`: native app build. The existing `mmake fonts` asset target stays unchanged.
- `mmake preview-fonts`: standalone Linux window.
- `mmake ui`: full desktop, catalogue entry and Files.app installation panel.

Linux reads host system font directories but writes only the isolated mochiOS
preview font folder (`MOCHIOS_PREVIEW_CONFIG_ROOT/fonts`). It never changes host
font installations. The full desktop discards its session font folder on exit.
The standalone preview has no file-panel broker; use `mmake ui` for installation.

Opening a font creates a validated, disabled snapshot in the reserved user-font
`.previews` folder. Discovery excludes this folder, so opening does not install
or activate the font. File-backed aliases also let the Linux desktop renderer
read the exact preview. Installation uses the snapshot, never a reopened source.
Snapshots are removed when their last owner closes; storage refuses more than
eight files or 128 MiB. A crash may leave snapshots behind in that folder.

Google Fonts search/download, variable-axis editing and remote font libraries are
not implemented in this local-management stage. No network capability is requested.

- [Font management, rendering and verification](docs/fonts.md)
