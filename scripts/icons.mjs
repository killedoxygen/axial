// Draws the app icons and the favicon from assets/brand-mark.json.
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import mark from "../assets/brand-mark.json" with { type: "json" };

process.chdir(path.dirname(import.meta.dirname));
const out = mkdtempSync(path.join(tmpdir(), "axial-icons-"));

function draw(name, [x, y, width, height], plate, ...options) {
  const svg = path.join(out, `${name}.svg`);
  const { face, left_gills, right_gills } = mark.paths;
  const shapes = [face, left_gills, right_gills].map((d) => `<path fill="${mark.color}" fill-rule="evenodd" d="${d}"/>`);
  writeFileSync(
    svg,
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${x} ${y} ${width} ${height}" width="${width}" height="${height}">${plate}${shapes.join("")}</svg>\n`,
  );
  execFileSync("cargo", ["tauri", "icon", svg, "--output", path.join(out, name), ...options], { stdio: "inherit" });
}

const { x, y, width, height, radius, fill } = mark.background;
const plate = `<rect x="${x}" y="${y}" width="${width}" height="${height}" rx="${radius}" fill="${fill}"/>`;
draw("app", [x, y, width, height], plate);
draw("favicon", mark.view_box, "", "--png", "32");
copyFileSync(path.join(out, "app/icon.png"), "apps/desktop/icons/icon.png");
copyFileSync(path.join(out, "app/icon.ico"), "apps/desktop/icons/icon.ico");
copyFileSync(path.join(out, "favicon/32x32.png"), "frontend/static/favicon.png");
rmSync(out, { recursive: true });
