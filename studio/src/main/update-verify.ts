// The check an installed Studio makes of a downloaded update before it
// installs it (#1541; docs/studio-packaging.md, "What an update is checked
// against"). The installers have no code-signing certificate, so the
// hashes in a release's `latest*.yml` prove only that the files match each
// other: whoever could replace one could replace both. Each installer is
// therefore signed as the compiler's binaries are (SPEC §14.3,
// `folio-release sign`): an Ed25519 signature, in `<installer>.sig` beside
// it on the release, of its path on the channel and its SHA-256, checked
// against the release keys compiled into Studio. No key is compiled in
// until the first release (D-75-6), so until then no update is installed.
// Pure: no Electron, so that the tests can run it.

import { createHash, createPublicKey, verify } from "node:crypto";
import { basename } from "node:path";

/**
 * The release keys Studio trusts, each the 32 bytes of an Ed25519 public
 * key as 64 hexadecimal digits: the keys of `RELEASE_KEYS` in
 * `crates/folio/src/toolchain.rs`, kept in step with them. None until the
 * first release.
 */
export const RELEASE_KEYS: readonly string[] = [];

/** Where a release's files are downloaded from: the repository electron-builder.yml's `publish` names. */
export const RELEASE_DOWNLOADS = "https://github.com/amgo100/folio/releases/download";

/** The path on the channel a release file of `version` is signed under: `download/v0.1.0/<name>`. */
export function channelPath(version: string, file: string): string {
  return `download/v${version}/${basename(file)}`;
}

/** Where the signature of a release file of `version` is downloaded from. */
export function signatureUrl(version: string, file: string): string {
  return `${RELEASE_DOWNLOADS}/v${version}/${encodeURIComponent(basename(file))}.sig`;
}

/** What a release key signs for a file, as `folio::toolchain::signed_message` writes it. */
export function signedMessage(name: string, bytes: Uint8Array): Buffer {
  const hash = createHash("sha256").update(bytes).digest("hex");
  return Buffer.from(`folio release signature 1\n${name}\nsha256:${hash}\n`, "utf8");
}

/** The DER prefix of an Ed25519 public key in SubjectPublicKeyInfo form, before its 32 bytes. */
const SPKI_ED25519 = Buffer.from("302a300506032b6570032100", "hex");

/**
 * Whether `signature`, the text of a `.sig` file (128 hexadecimal digits),
 * signs the file `name` with these bytes with one of `keys`. False for no
 * key, a malformed signature or key, or bytes that are not the ones signed.
 */
export function verifySignature(keys: readonly string[], name: string, bytes: Uint8Array, signature: string): boolean {
  const text = signature.trim();
  if (!/^[0-9a-fA-F]{128}$/.test(text)) return false;
  const raw = Buffer.from(text, "hex");
  const message = signedMessage(name, bytes);
  return keys.some((hex) => {
    if (!/^[0-9a-fA-F]{64}$/.test(hex)) return false;
    try {
      const key = createPublicKey({ key: Buffer.concat([SPKI_ED25519, Buffer.from(hex, "hex")]), format: "der", type: "spki" });
      // OpenSSL's verification, which refuses a non-canonical signature
      // as the compiler's `verify_strict` does; its other refusals, of
      // weak keys, do not apply to the keys compiled in.
      return verify(null, message, key, raw);
    } catch {
      return false;
    }
  });
}

/** What `vetUpdate` needs: the keys, and how to read a file and fetch a signature. */
export interface VetOptions {
  keys: readonly string[];
  read(file: string): Promise<Uint8Array>;
  /** The text at a URL, or a rejection where it cannot be fetched. */
  fetchText(url: string): Promise<string>;
}

/**
 * Checks a downloaded update, `file` of release `version`, against its
 * signature on the release. Answers null where it may be installed, else
 * why not.
 */
export async function vetUpdate(version: string, file: string, options: VetOptions): Promise<string | null> {
  if (options.keys.length === 0) return "this Studio trusts no release key yet";
  let signature: string;
  try {
    signature = await options.fetchText(signatureUrl(version, file));
  } catch (e) {
    return `the update's signature could not be fetched: ${e instanceof Error ? e.message : String(e)}`;
  }
  const bytes = await options.read(file);
  return verifySignature(options.keys, channelPath(version, file), bytes, signature)
    ? null
    : "the update is not signed with a release key";
}
