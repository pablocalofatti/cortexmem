"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const crypto = require("crypto");

const { isAllowedUrl, verifyAttestation, verifyChecksum } = require("../scripts/install.js");

const ARCHIVE = "cortexmem-linux-x64.tar.gz";
const PAYLOAD = Buffer.from("fake-tarball-bytes");
const PAYLOAD_SHA = crypto.createHash("sha256").update(PAYLOAD).digest("hex");
const SUMS = `${PAYLOAD_SHA}  ${ARCHIVE}\n${"0".repeat(64)}  cortexmem-darwin-arm64.tar.gz\n`;

test("should accept an archive whose sha256 matches SHA256SUMS", () => {
  assert.doesNotThrow(() => verifyChecksum(PAYLOAD, ARCHIVE, SUMS));
});

test("should reject a tampered archive", () => {
  const tampered = Buffer.concat([PAYLOAD, Buffer.from("x")]);

  assert.throws(() => verifyChecksum(tampered, ARCHIVE, SUMS), /Checksum mismatch/);
});

test("should reject an archive missing from SHA256SUMS", () => {
  assert.throws(
    () => verifyChecksum(PAYLOAD, "cortexmem-linux-arm64.tar.gz", SUMS),
    /not listed/
  );
});

test("should allow GitHub release hosts over https", () => {
  for (const url of [
    "https://github.com/pablocalofatti/cortexmem/releases/download/v1.4.1/SHA256SUMS",
    "https://objects.githubusercontent.com/github-production-release-asset/abc",
    "https://release-assets.githubusercontent.com/github-production-release-asset/abc",
  ]) {
    assert.equal(isAllowedUrl(url), true, url);
  }
});

test("should reject non-GitHub hosts, plain http, userinfo and custom ports", () => {
  for (const url of [
    "http://github.com/pablocalofatti/cortexmem/releases/download/v1.4.1/SHA256SUMS",
    "https://evil.example/cortexmem-linux-x64.tar.gz",
    "https://github.com.evil.example/x",
    "https://github.com@evil.example/x",
    "https://user:pass@github.com/x",
    "https://github.com:8443/x",
    "not a url",
  ]) {
    assert.equal(isAllowedUrl(url), false, url);
  }
});

function fakeGh({ loggedIn, verifies, missing = false }) {
  return (command, args) => {
    if (missing) {
      return { error: new Error("spawn gh ENOENT"), status: null };
    }
    if (args[0] === "auth") {
      return { status: loggedIn ? 0 : 1 };
    }
    return { status: verifies ? 0 : 1 };
  };
}

test("should fall back to the checksum when gh is missing", () => {
  assert.equal(verifyAttestation("x.tar.gz", {}, fakeGh({ missing: true })), "unavailable");
});

test("should fall back to the checksum when gh is not logged in", () => {
  assert.equal(
    verifyAttestation("x.tar.gz", {}, fakeGh({ loggedIn: false, verifies: true })),
    "unavailable"
  );
});

test("should accept a tarball whose attestation verifies", () => {
  assert.equal(
    verifyAttestation("x.tar.gz", {}, fakeGh({ loggedIn: true, verifies: true })),
    "verified"
  );
});

test("should refuse a tarball whose attestation does not verify", () => {
  assert.throws(
    () => verifyAttestation("x.tar.gz", {}, fakeGh({ loggedIn: true, verifies: false })),
    /Build provenance check failed/
  );
});

test("should pin the attestation to the release workflow", () => {
  const calls = [];
  const run = (command, args) => {
    calls.push(args);
    return { status: 0 };
  };

  verifyAttestation("x.tar.gz", {}, run);

  const verifyArgs = calls.find((args) => args[0] === "attestation");
  const flag = verifyArgs.indexOf("--signer-workflow");
  assert.notEqual(flag, -1);
  assert.equal(verifyArgs[flag + 1], "pablocalofatti/cortexmem/.github/workflows/release.yml");
});

test("should skip the attestation check when explicitly disabled", () => {
  const env = { CORTEXMEM_SKIP_ATTESTATION: "1" };

  assert.equal(
    verifyAttestation("x.tar.gz", env, fakeGh({ loggedIn: true, verifies: false })),
    "skipped"
  );
});
