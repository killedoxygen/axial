#!/usr/bin/env node
// Stages a verified candidate for publication: release files, notes, and the update feed.
import { copyFile, mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { PLATFORMS } from "./matrix.mjs";
import { changelogRelease, check, digest, jsonFile, main, options, writeJson } from "./contract.mjs";
import { releaseReadiness } from "../../acceptance/native/verify.mjs";

const REPOSITORY = "https://github.com/killedoxygen/axial";
const PUBLISHED_ROLES = new Set(["installer", "portable-archive", "updater", "updater-signature"]);
const SITE = "https://updates.axial.run";
const NOTICE = `**New to Axial?** Go to **${SITE}**. It picks the right download for your computer and shows exactly what to click when your system asks whether to open it.

Axial isn't signed with a paid certificate, so macOS and Windows warn once. The guide walks you through it in about a minute; after that Axial updates itself.

This is a pre-release.`;
// The file each platform's download button offers.
const DOWNLOAD_ROLE = { linux: "updater", win32: "updater", darwin: "installer" };
const RELEASE_SLOT = '<script id="release" type="application/json">null</script>';

export async function stagePublication({ source, assets, evidence, publicKey, changelog, guide, output, now = new Date() }) {
  const readiness = await releaseReadiness({ source, assets, evidence, publicKey });
  await mkdir(output, { recursive: true });
  await writeJson(path.join(output, "readiness.json"), readiness);
  check(readiness.release_ready, "candidate_not_ready");
  const release = path.join(output, "release");
  const site = path.join(output, "site");
  await mkdir(release, { recursive: true });
  await mkdir(site, { recursive: true });
  const platforms = {};
  const downloads = {};
  const sums = [];
  for (const manifest of readiness.platforms) {
    const { platform } = manifest;
    const info = PLATFORMS[platform];
    const directory = path.join(assets, platform);
    for (const file of manifest.files.filter((item) => PUBLISHED_ROLES.has(item.role))) {
      const target = path.join(release, file.name);
      await copyFile(path.join(directory, file.name), target);
      check(await digest(target) === file.sha256, "staged_artifact_mismatch");
      if (file.role !== "updater-signature") sums.push(`${file.sha256}  ${file.name}`);
    }
    const offered = manifest.files.find((item) => item.role === DOWNLOAD_ROLE[info.os]);
    downloads[platform] = { name: offered.name, bytes: offered.bytes, url: `${REPOSITORY}/releases/download/${source.tag}/${offered.name}` };
    const updater = manifest.files.find((item) => item.role === "updater");
    platforms[`axial-${info.updater}`] = {
      signature: (await readFile(path.join(release, `${updater.name}.sig`), "utf8")).trim(),
      url: `${REPOSITORY}/releases/download/${source.tag}/${updater.name}`,
    };
  }
  await writeFile(path.join(release, "SHA256SUMS"), `${sums.sort((a, b) => a.slice(66).localeCompare(b.slice(66))).join("\n")}\n`, { flag: "wx" });
  const { notes } = changelogRelease(changelog, source.version);
  await writeFile(path.join(output, "notes.md"), `${NOTICE}\n\n${notes}\n`, { flag: "wx" });
  const page = `${REPOSITORY}/releases/tag/${source.tag}`;
  const feed = { version: source.version, notes: page, notes_url: page, pub_date: now.toISOString(), platforms };
  await writeJson(path.join(site, "latest.json"), feed);
  check(guide.split(RELEASE_SLOT).length === 2, "guide_release_slot_missing");
  const data = JSON.stringify({ version: source.version, page, downloads }).replaceAll("<", "\\u003c");
  await writeFile(path.join(site, "index.html"), guide.replace(RELEASE_SLOT, () => RELEASE_SLOT.replace("null", () => data)), { flag: "wx" });
  check(Object.keys(platforms).length === Object.keys(PLATFORMS).length, "feed_platforms_incomplete");
  return { tag: source.tag, feed_sha256: await digest(path.join(site, "latest.json")), files: sums.length };
}

main(import.meta.url, async () => {
  const required = ["source", "assets", "evidence", "public-key", "changelog", "guide", "output"];
  const o = options(process.argv.slice(2), [...required, "site"], required);
  const now = o.site ? new Date((await jsonFile(path.join(o.site, "latest.json"))).pub_date) : undefined;
  const result = await stagePublication({ source: await jsonFile(o.source), assets: o.assets, evidence: o.evidence, publicKey: o["public-key"], changelog: await readFile(o.changelog, "utf8"), guide: await readFile(o.guide, "utf8"), output: o.output, now });
  if (o.site) for (const name of ["index.html", "latest.json"]) {
    check(await digest(path.join(o.site, name)) === await digest(path.join(o.output, "site", name)), "site_release_mismatch");
  }
  return result;
});
