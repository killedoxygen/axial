// Draws the app icons and the favicon from assets/brand-mark.json.
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import mark from "../assets/brand-mark.json" with { type: "json" };

process.chdir(path.dirname(import.meta.dirname));
const out = mkdtempSync(path.join(tmpdir(), "axial-icons-"));

function draw(name, viewBox, content, ...options) {
  const svg = path.join(out, `${name}.svg`);
  const [, , width, height] = viewBox;
  writeFileSync(
    svg,
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${viewBox.join(" ")}" width="${width}" height="${height}">${content}</svg>\n`,
  );
  execFileSync("cargo", ["tauri", "icon", svg, "--output", path.join(out, name), ...options], { stdio: "inherit" });
}

const { face, left_gills, right_gills } = mark.paths;
const shapes = [face, left_gills, right_gills].map((d) => `<path fill-rule="evenodd" d="${d}"/>`).join("");
const colours = `<linearGradient id="tile" x2="0" y2="1"><stop stop-color="#263621"/><stop offset="1" stop-color="#0B100A"/></linearGradient>
  <linearGradient id="skin" gradientUnits="userSpaceOnUse" x2="0" y1="70" y2="380"><stop stop-color="#ABF09A"/><stop offset="1" stop-color="#74CA63"/></linearGradient>`;
const { x, y, width, height, radius } = mark.background;
draw(
  "app",
  [x, y, width, height],
  `${colours}
  <rect fill="url(#tile)" x="${x}" y="${y}" width="${width}" height="${height}" rx="${radius}"/>
  <g fill="url(#skin)">${shapes}</g>`,
);
draw("favicon", mark.view_box, `<g fill="${mark.color}">${shapes}</g>`, "--png", "32");

// The Mac's tile has Apple's corners and lies on whole pixels at every size.
// Its edge stays plain: macOS 26 trims it and adds the shine itself.
draw(
  "mac",
  [0, 0, 1024, 1024],
  `${colours}
  <filter id="shadow" color-interpolation-filters="sRGB"><feDropShadow dx="0" dy="7" stdDeviation="7" flood-opacity=".3"/></filter>
  <path fill="url(#tile)" filter="url(#shadow)" d="M381.9 96C299.5 96 258.4 96 221.3 108.2L214.1 110C165.7 127.6 127.6 165.7 110 214.1C96 258.4 96 299.5 96 381.9L96 642.1C96 724.5 96 765.6 108.2 802.7L110 809.9C127.6 858.3 165.7 896.4 214.1 914C258.4 928 299.5 928 381.9 928L642.1 928C724.5 928 765.6 928 802.7 915.8L809.9 914C858.3 896.4 896.4 858.3 914 809.9C928 765.6 928 724.5 928 642.1L928 381.9C928 299.5 928 258.4 915.8 221.3L914 214.1C896.4 165.7 858.3 127.6 809.9 110C765.6 96 724.5 96 642.1 96Z"/>
  <g fill="url(#skin)" filter="url(#shadow)" transform="translate(158 188) scale(1.416)">${shapes}</g>`,
);
copyFileSync(path.join(out, "app/icon.png"), "apps/desktop/icons/icon.png");
copyFileSync(path.join(out, "app/icon.ico"), "apps/desktop/icons/icon.ico");
copyFileSync(path.join(out, "favicon/32x32.png"), "frontend/static/favicon.png");
copyFileSync(path.join(out, "mac/icon.icns"), "apps/desktop/icons/macos/icon.icns");
rmSync(out, { recursive: true });
