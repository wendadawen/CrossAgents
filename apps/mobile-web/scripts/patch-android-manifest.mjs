import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const manifestPath = fileURLToPath(
  new URL("../src-tauri/gen/android/app/src/main/AndroidManifest.xml", import.meta.url),
);

if (!existsSync(manifestPath)) {
  console.error(`patch-android-manifest: missing ${manifestPath}`);
  process.exit(1);
}

let xml = readFileSync(manifestPath, "utf8");

const requiredLines = [
  '<uses-permission android:name="android.permission.INTERNET" />',
  '<uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />',
  '<uses-permission android:name="android.permission.CAMERA" />',
  '<uses-feature android:name="android.hardware.camera" android:required="false" />',
];

const additions = requiredLines.filter((line) => !xml.includes(line));
if (additions.length > 0) {
  const inserted = additions.map((line) => `    ${line}`).join("\n");
  if (!xml.includes("<application")) {
    console.error("patch-android-manifest: <application not found in AndroidManifest.xml");
    process.exit(1);
  }
  xml = xml.replace("<application", `${inserted}\n    <application`);
}

if (!xml.includes("android:usesCleartextTraffic=")) {
  xml = xml.replace("<application", '<application\n        android:usesCleartextTraffic="true"');
}

writeFileSync(manifestPath, xml);
console.log("patch-android-manifest: updated", manifestPath);
