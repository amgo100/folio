// The check of a downloaded update before Studio installs it (#1541,
// `update-verify.ts`): an Ed25519 signature of the file's path on the
// channel and its SHA-256, as `folio-release sign` writes it.
import assert from "node:assert/strict";
import { generateKeyPairSync, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  channelPath, RELEASE_KEYS, signatureUrl, signedMessage, verifySignature, vetUpdate,
} from "../dist/main/update-verify.js";

/** A key made for the test, with its public half as `RELEASE_KEYS` writes it. */
function keyPair() {
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  const der = publicKey.export({ format: "der", type: "spki" });
  return { privateKey, hex: der.subarray(der.length - 32).toString("hex") };
}

function signFile(privateKey, name, bytes) {
  return sign(null, signedMessage(name, bytes), privateKey).toString("hex") + "\n";
}

test("the signed message is the compiler's", () => {
  // `folio::toolchain::signed_message`, with a signature that
  // `folio-release sign` wrote for these bytes under this name.
  const bytes = Buffer.from("folio studio test update");
  const name = "download/v0.0.0/folio-x86_64-linux";
  const key = "41e5d53d45ebc746db59c415e362a8065ab45cfc1a108acf4d6f5bda09e5eed5";
  const signature = "538877a720e2e9563351f8c4cb008a6c8c5987aafaf09d8627680adf20e14657"
    + "fb99d0ef41ce35c2eacf015b45eb2ae07ed0da97f9145c1761bef5e6448f6b08";
  assert.match(signedMessage(name, bytes).toString(), /^folio release signature 1\ndownload\/v0\.0\.0\/folio-x86_64-linux\nsha256:[0-9a-f]{64}\n$/);
  assert.equal(verifySignature([key], name, bytes, signature), true);
  assert.equal(verifySignature([key], name, Buffer.from("folio studio test updatE"), signature), false);
});

test("an installer is signed under its path on the channel", () => {
  const file = "/home/u/.cache/folio-studio-updater/pending/folio-studio-1.2.0-linux-x86_64.AppImage";
  assert.equal(channelPath("1.2.0", file), "download/v1.2.0/folio-studio-1.2.0-linux-x86_64.AppImage");
  assert.equal(
    signatureUrl("1.2.0", file),
    "https://github.com/amgo100/folio/releases/download/v1.2.0/folio-studio-1.2.0-linux-x86_64.AppImage.sig",
  );
});

test("Studio trusts the compiler's release keys", () => {
  // `RELEASE_KEYS` in crates/folio/src/toolchain.rs, as hexadecimal.
  const source = readFileSync(new URL("../../crates/folio/src/toolchain.rs", import.meta.url), "utf8");
  const list = source.match(/pub const RELEASE_KEYS: &\[\[u8; 32\]\] = &\[([^;]*)\];/);
  assert.ok(list, "RELEASE_KEYS is where this test reads it");
  const keys = [...list[1].matchAll(/\[([^\]]*)\]/g)].map((m) =>
    m[1].split(",").map((b) => b.trim()).filter(Boolean).map((b) => Number(b).toString(16).padStart(2, "0")).join(""));
  assert.deepEqual([...RELEASE_KEYS], keys);
});

test("an update is installed only with a release key's signature of its bytes", async () => {
  const { privateKey, hex } = keyPair();
  const other = keyPair();
  const version = "1.2.0";
  const file = "/cache/pending/folio-studio-1.2.0-linux-x86_64.AppImage";
  const bytes = Buffer.from("the update's bytes");
  const name = channelPath(version, file);
  const files = new Map([[file, bytes]]);
  const signatures = new Map();
  const fetched = [];
  const options = (keys) => ({
    keys,
    read: async (f) => files.get(f),
    fetchText: async (url) => {
      fetched.push(url);
      if (!signatures.has(url)) throw new Error("404 Not Found");
      return signatures.get(url);
    },
  });
  const url = signatureUrl(version, file);

  // No key trusted: nothing is fetched or installed.
  assert.match(await vetUpdate(version, file, options([])), /no release key/);
  assert.deepEqual(fetched, []);

  // No signature on the release.
  assert.match(await vetUpdate(version, file, options([hex])), /could not be fetched: 404/);

  // Signed by the release key.
  signatures.set(url, signFile(privateKey, name, bytes));
  assert.equal(await vetUpdate(version, file, options([hex])), null);
  assert.equal(await vetUpdate(version, file, options([other.hex, hex])), null);

  // Bytes that are not the ones signed, as from a release whose installer
  // and `latest*.yml` were both replaced.
  files.set(file, Buffer.from("the update's bytez"));
  assert.match(await vetUpdate(version, file, options([hex])), /not signed with a release key/);
  files.set(file, bytes);

  // Signed by another key, or for another file or version.
  signatures.set(url, signFile(other.privateKey, name, bytes));
  assert.match(await vetUpdate(version, file, options([hex])), /not signed/);
  signatures.set(url, signFile(privateKey, channelPath("1.1.0", file), bytes));
  assert.match(await vetUpdate(version, file, options([hex])), /not signed/);
  signatures.set(url, signFile(privateKey, "download/v1.2.0/folio-studio-1.2.0-windows-x64.exe", bytes));
  assert.match(await vetUpdate(version, file, options([hex])), /not signed/);

  // A malformed signature or key.
  signatures.set(url, "not a signature");
  assert.match(await vetUpdate(version, file, options([hex])), /not signed/);
  signatures.set(url, signFile(privateKey, name, bytes));
  assert.match(await vetUpdate(version, file, options(["00"])), /not signed/);
});
