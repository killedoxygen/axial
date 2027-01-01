# Delivery Assets

`assets/brand-mark.json` is the only Axial mark geometry and color source.
`frontend/src/ui/Logo.tsx` renders that source directly.

The mark is an axolotl face in three parts: `face`, `left_gills` and
`right_gills`. `background` is the app-icon plate and sets the icon bounds, so
it extends past `view_box` to give the mark its margin.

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

## Loader marks

`vanilla_icon.svg`, `fabric_icon.svg`, `forge_icon.svg`, `neoforge_icon.svg`
and `quilt_icon.svg` under `frontend/static/` are repository-authored redrawings
of each loader's own logo: the creeper's face, Fabric's length of cloth,
Forge's anvil, NeoForge's fox, and Quilt's nine patches with one turned. They
are rendered as monochrome CSS masks in creation tiles, downloads and instance
tiles, so the theme owns their colour.

The five are one set and are redrawn together:

- A 24 by 24 view box that the art fills edge to edge on its longer axis, with
  no per-loader offsets in CSS. Each mark is centred on its mass, not its
  bounds: Quilt on its three by three grid with only the turned patch reaching
  past it, the anvil on its centre of area so the long horn does not pull the
  body off centre.
- Solid `evenodd` paths with no colour or stroke. A mark is one path at full
  strength, or two: a first path at `opacity="0.6"` and a full one over it.
- Geometry comes from the logo. The creeper sits on a six by six module of 4.
  Fabric and the fox keep their logos' cell maps (13 by 14 and 12 by 13 cells)
  with every step rounded. The anvil follows Forge's outline: long horn, one
  slit, heel carried past the body, spread feet.
- Two strengths are only for a logo whose own artwork plainly contrasts light
  and dark regions. Today that is the fox alone: its ears, eye whites and
  muzzle are full and its face is 0.6, with no seam between them, and its
  black pupils and nose stay open. Do not add a second strength to a logo that
  does not show the difference itself.
- The other four are one strength. Where their parts need telling apart they
  are separate pieces set apart by a seam: Fabric's turned end and Quilt's
  patches.

Keep each loader recognisable as its logo; do not replace a mark with a neutral
glyph or a generic drawing of the subject. They are Axial's drawings, not the
projects' official artwork, and are used only to name the loader an instance
runs. The loaders' names and logos remain their owners'.

## Launcher marks

The import names other launchers with `launcher_<name>.svg` under
`frontend/static/`, rendered as CSS masks like the loader marks. The official
launcher has the vanilla mark, and ElyPrismLauncher and Freesm Launcher have
Prism's, because their logos have the same shape.

- `modrinth` and `curseforge` are byte-exact from Simple Icons.
- `prism` and `multimc` are Axial's own drawings on the same 24 by 24 view box:
  a hexagon around its cube, and a grass block with the infinity sign.
  MultiMC's licence leaves its logo out.
- The others follow the logo that each launcher ships, reduced to one colour
  and to what is still clear at 12 pixels. Where the launcher has a vector
  file, the mark uses its outlines; `hmcl`, `legacy`, `pcl`, `quantum`,
  `tlauncher` and `ultimmc` are drawn after pictures.

A mark only says which launcher an instance comes from. The names and logos
remain their owners'.

## Interface icons

The interface icon registry in `frontend/src/ui/Icons.tsx` exposes 52 semantic
names backed by exact `lucide-preact@1.25.0`. UI component contracts accept the
closed `IconName` union; backend and domain strings remain untyped until a UI
presenter maps them to that union. The `stroke` prop maps directly to Lucide's
`strokeWidth`, preserving intentional per-surface weight adjustments.

The byte-exact upstream ISC/MIT notice ships at
`frontend/static/licenses/Lucide-ISC.txt`. Update it together with the package.

## Worlds empty art

The Worlds empty state uses the repository-authored masks
`frontend/static/worlds-empty-base.svg` and
`frontend/static/worlds-empty-accent.svg`. Keep their shared view box and
separate base/accent geometry so theme colors remain CSS-owned.

## Default skins

`frontend/static/skins/` holds Minecraft's nine default player skins: Steve,
Alex, Ari, Efe, Kai, Makena, Noor, Sunny and Zuri. Each PNG is byte-exact with
Mojang's texture of the same SHA-256 at `https://textures.minecraft.net/texture/`,
so its hash is its upstream address. They are Mojang's artwork, shipped only so
the skin library and player heads have the game's own defaults offline, under
the Minecraft Usage Guidelines.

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
