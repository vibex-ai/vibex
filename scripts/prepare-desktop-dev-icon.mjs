import {
  constants,
  copyFileSync,
  mkdirSync,
  renameSync,
  rmSync,
  writeFileSync
} from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

let seq = 0;

function makeTempSiblingPath(targetPath) {
  return join(dirname(targetPath), `.${basename(targetPath)}.tmp.${process.pid}.${seq++}`);
}

function copyFileAtomically(sourcePath, targetPath) {
  let tmpPath = "";
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const candidate = makeTempSiblingPath(targetPath);
    try {
      copyFileSync(sourcePath, candidate, constants.COPYFILE_EXCL);
      tmpPath = candidate;
      break;
    } catch (err) {
      if (err && typeof err === "object" && err.code === "EEXIST") {
        continue;
      }
      rmSync(candidate, { force: true });
      throw err;
    }
  }
  if (!tmpPath) {
    throw new Error(`could not allocate unique temporary file for ${targetPath}`);
  }
  try {
    renameSync(tmpPath, targetPath);
  } catch (err) {
    rmSync(tmpPath, { force: true });
    throw err;
  }
}

function writeFileAtomically(targetPath, content) {
  let tmpPath = "";
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const candidate = makeTempSiblingPath(targetPath);
    try {
      writeFileSync(candidate, content, { encoding: "utf8", flag: "wx", mode: 0o644 });
      tmpPath = candidate;
      break;
    } catch (err) {
      if (err && typeof err === "object" && err.code === "EEXIST") {
        continue;
      }
      rmSync(candidate, { force: true });
      throw err;
    }
  }
  if (!tmpPath) {
    throw new Error(`could not allocate unique temporary file for ${targetPath}`);
  }
  try {
    renameSync(tmpPath, targetPath);
  } catch (err) {
    rmSync(tmpPath, { force: true });
    throw err;
  }
}

if (process.platform === "linux") {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const dataHome = resolve(process.env.XDG_DATA_HOME || join(homedir(), ".local", "share"));
  const appId = "dev.vibex.desktop.preview";
  const desktopDir = join(dataHome, "applications");
  const iconSizes = [16, 24, 32, 48, 64, 128, 256, 1024];

  mkdirSync(desktopDir, { recursive: true });
  for (const size of iconSizes) {
    const iconDir = join(dataHome, "icons", "hicolor", `${size}x${size}`, "apps");
    const sourceName = size === 1024 ? "icon.png" : `icon-${size}.png`;
    mkdirSync(iconDir, { recursive: true });
    copyFileAtomically(
      join(root, "apps", "desktop", "assets", "app-icons", sourceName),
      join(iconDir, `${appId}.png`)
    );
  }
  const iconPath = join(dataHome, "icons", "hicolor", "256x256", "apps", `${appId}.png`);
  const desktopPath = join(desktopDir, `${appId}.desktop`);
  writeFileAtomically(
    desktopPath,
    `[Desktop Entry]\nName=Vibex Preview\nComment=Vibex development desktop application\nExec=${join(root, "target", "debug", "vibex-desktop")}\nIcon=${iconPath}\nNoDisplay=true\nStartupWMClass=${appId}\nTerminal=false\nType=Application\n`
  );
}
