# Pictures and their rights

## App icons

`node scripts/icons.mjs` draws these files with `cargo tauri icon`:

- `apps/desktop/icons/icon.png`
- `apps/desktop/icons/icon.ico`
- `frontend/static/favicon.png`

`apps/desktop/icons/macos/icon.icns` comes from Apple's Icon Composer. Replace
it only after the owner has approved the new one by eye.

## Promotional art

`docs/brand/` holds the README banner (`banner.svg`, with a `banner.png`
raster at twice its size) and the 1280 by 640 social card
(`social-preview.svg` and `.png`). Both draw the mark from
`assets/brand-mark.json` in the five accent presets and set their text as
Manrope outlines, so they render the same without the font. Redraw them when
the mark changes. GitHub's social preview is uploaded by hand in the
repository settings.

`docs/brand/discord/` holds the pictures of Axial's Discord application, each as
SVG and as the 1024 by 1024 PNG that is uploaded by hand in Discord's developer
portal. `axial` is the application's icon and the large picture of the activity;
the other three are its small pictures. Their file names are the asset names that
`apps/desktop/src/presence/activity.rs` sends. They fill the whole square,
because Discord rounds the corners itself.

## Logos of others

The loader and launcher marks in `frontend/static/` are Axial's redrawings of
each project's own logo, except for `launcher_modrinth.svg` and
`launcher_curseforge.svg`, which are unchanged files of Simple Icons. MultiMC's
licence leaves its logo out, so its mark is a drawing of our own. Marks only say
which loader or launcher is meant. The names and logos remain their owners'.

## Default skins

`frontend/static/skins/` holds Minecraft's nine default player skins: Steve,
Alex, Ari, Efe, Kai, Makena, Noor, Sunny and Zuri. Each PNG is the
unchanged file from `https://textures.minecraft.net/texture/`, where its address
is its SHA-256. They are Mojang's artwork and are shipped, under the Minecraft
Usage Guidelines, so that the skins and player heads are there offline.

## First game photos

`frontend/static/play/` holds the six pictures of the last setup step: `before`,
`plain`, `shaders`, `mods`, `pack` and `old`. The step shows five of them:
`before` takes the place of `old` when another launcher is found. We
photographed all six in the running game for Axial. None comes from the gallery
of a modpack, because many of those reserve all rights. `plain` and `shaders`
show the same village from the same spot, so take those two together. The
artwork in the pictures stays Mojang's and the mod authors', under the Minecraft
Usage Guidelines.

## Third-party assets

| Files in `frontend/static` | Source | Licence |
|---|---|---|
| `fonts/GeistMono-*` | [vercel/geist-font](https://github.com/vercel/geist-font/tree/63b548e95d4821c66fb74f9f93c7c8a693d48301) | SIL OFL 1.1, notice beside the font |
| `fonts/Manrope-*` | [google/fonts](https://github.com/google/fonts/tree/8f9a401dbb3793e0d1264b15d96aa253f05280f5/ofl/manrope) | SIL OFL 1.1, notice beside the font |
| `licenses/Lucide-ISC.txt` | [lucide-icons/lucide](https://github.com/lucide-icons/lucide/tree/5136572c10214634858fcf5f726b2a9d26683918) | ISC and MIT |
| `launcher_modrinth.svg`, `launcher_curseforge.svg` | [simple-icons/simple-icons](https://github.com/simple-icons/simple-icons/tree/8bfa5320cbdd23ae5160ec5bb74e8464d1f48480) | CC0 1.0 |
| `microsoft-auth-symbol.svg` | [Microsoft identity platform docs](https://github.com/MicrosoftDocs/entra-docs/tree/a10b4ac591ce9ac1c31f21a444fcad1da7f5a888/docs/identity-platform) | [Branding rules](https://learn.microsoft.com/en-us/entra/identity-platform/howto-add-branding-in-apps): only inside Microsoft sign-in controls |
