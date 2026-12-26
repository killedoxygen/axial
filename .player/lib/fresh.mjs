// A new computer: installs the package from a folder and goes through the first pages in the window, up to a game with mods and one without.
import { execSync } from 'node:child_process';
import { existsSync, readdirSync, renameSync, statSync } from 'node:fs';
import * as ui from './ui.mjs';
import * as g from './play.mjs';
import * as st from './stop.mjs';
export function install(folder) {
  if (ui.win) execSync(`powershell -NoProfile -Command "$k='HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments'; New-Item $k -Force | Out-Null; Set-ItemProperty $k -Name 'axial-desktop.exe' -Value '--remote-debugging-port=9333'"`);
  st.kill(); const files = readdirSync(folder);
  if (ui.win) execSync(`${folder}\\${files.find((f) => /setup\.exe$/.test(f))} /S`); else execSync(`mkdir -p ~/Downloads; rm -f ~/Downloads/Axial.AppImage; cp ${folder}/*.AppImage ~/Downloads/Axial.AppImage; chmod +x ~/Downloads/Axial.AppImage`);
  console.log('installed', statSync(st.APP).size, ui.win ? '' : execSync('sha256sum ~/Downloads/Axial.AppImage | cut -c1-12').toString().trim());
}
export async function begin({ mods = ['Fabric API', 'Sodium', 'Mod Menu'], version = '1.21.1', vanilla = 'Vanilla' } = {}) {
  if (existsSync(ui.profile)) renameSync(ui.profile, ui.profile + '.' + Date.now());
  const p = await st.open(); await p.click('Continue'); await ui.wait(2000); await p.click('css:#cp-player-name'); await p.type('LabUser'); await ui.wait(2500); await p.key('Enter'); await ui.wait(5000);
  await p.click('With mods'); await ui.wait(1500); await p.click('css:.cp-ob-word[aria-label^="Minecraft version"]'); await ui.wait(1200); await p.type(version); await ui.wait(1200); await p.key('Enter'); await ui.wait(1200); await p.pic('onboarding');
  await p.click('Install'); console.log('first game', JSON.stringify(await g.queue(p))); await ui.wait(1500); await p.pic('first');
  for (const n of mods) await g.add(p, n).catch((e) => console.log(e.message.slice(0, 160))); console.log('mods', JSON.stringify(await g.queue(p))); if (vanilla) await g.create(p, vanilla, 'Vanilla', version);
  console.log(await st.states(p)); await p.pic('ready'); return p;
}
