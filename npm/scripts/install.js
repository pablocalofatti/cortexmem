"use strict";

const https = require("https");
const crypto = require("crypto");
const fs = require("fs");
const path = require("path");
const { execFileSync, spawnSync } = require("child_process");

const REPO = "pablocalofatti/cortexmem";
const SIGNER_WORKFLOW = `${REPO}/.github/workflows/release.yml`;
const CHECKSUMS_FILE = "SHA256SUMS";
const ALLOWED_HOSTS = new Set([
  "github.com",
  "objects.githubusercontent.com",
  "release-assets.githubusercontent.com",
]);

const PLATFORM_MAP = {
  "darwin-arm64": "cortexmem-darwin-arm64.tar.gz",
  "darwin-x64": "cortexmem-darwin-x64.tar.gz",
  "linux-arm64": "cortexmem-linux-arm64.tar.gz",
  "linux-x64": "cortexmem-linux-x64.tar.gz",
};

function getArchiveName() {
  const key = `${process.platform}-${process.arch}`;
  const archive = PLATFORM_MAP[key];
  if (!archive) {
    throw new Error(
      `Unsupported platform: ${key}. Supported: ${Object.keys(PLATFORM_MAP).join(", ")}`
    );
  }
  return archive;
}

function isAllowedUrl(url) {
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  return (
    parsed.protocol === "https:" &&
    parsed.port === "" &&
    parsed.username === "" &&
    parsed.password === "" &&
    ALLOWED_HOSTS.has(parsed.hostname)
  );
}

function verifyChecksum(data, archiveName, sumsText) {
  const entry = sumsText
    .split("\n")
    .map((line) => line.trim().split(/\s+/))
    .find(([, name]) => name === archiveName || name === `*${archiveName}`);
  if (!entry) {
    throw new Error(`${archiveName} is not listed in ${CHECKSUMS_FILE}; refusing to install`);
  }
  const expected = entry[0].toLowerCase();
  const actual = crypto.createHash("sha256").update(data).digest("hex");
  if (actual !== expected) {
    throw new Error(
      `Checksum mismatch for ${archiveName} (expected ${expected}, got ${actual}); refusing to install`
    );
  }
}

const SKIP_ATTESTATION_ENV = "CORTEXMEM_SKIP_ATTESTATION";

function runQuiet(command, args) {
  return spawnSync(command, args, { stdio: "ignore" });
}

// SHA256SUMS comes from the same release as the tarball, so it cannot prove where the
// binary was built. When the GitHub CLI is installed and logged in, the tarball's build
// provenance is also checked with `gh attestation verify`.
function verifyAttestation(tarballPath, env = process.env, run = runQuiet) {
  if (env[SKIP_ATTESTATION_ENV] === "1") {
    return "skipped";
  }
  const auth = run("gh", ["auth", "status"]);
  if (auth.error || auth.status !== 0) {
    return "unavailable";
  }
  const result = run("gh", [
    "attestation",
    "verify",
    tarballPath,
    "--repo",
    REPO,
    "--signer-workflow",
    SIGNER_WORKFLOW,
  ]);
  if (result.status !== 0) {
    throw new Error(
      `Build provenance check failed: 'gh attestation verify' found no valid attestation from ${SIGNER_WORKFLOW}; refusing to install. Set ${SKIP_ATTESTATION_ENV}=1 only for releases published before attestations were added`
    );
  }
  return "verified";
}

const ATTESTATION_MESSAGES = {
  verified: "Build provenance verified (GitHub artifact attestation).",
  skipped: `Skipped the build provenance check (${SKIP_ATTESTATION_ENV}=1).`,
  unavailable:
    "GitHub CLI (gh) not available or not logged in: only the SHA256SUMS checksum was verified. Install gh and run 'gh auth login' to also verify build provenance.",
};

const MAX_REDIRECTS = 5;
const HTTP_STATUS_OK = 200;
const HTTP_STATUS_REDIRECT_MIN = 300;
const HTTP_STATUS_REDIRECT_MAX = 399;

function download(url, redirectCount = 0) {
  return new Promise((resolve, reject) => {
    if (redirectCount > MAX_REDIRECTS) {
      reject(new Error(`Too many redirects (${MAX_REDIRECTS}), last URL: ${url}`));
      return;
    }
    if (!isAllowedUrl(url)) {
      reject(new Error(`Refusing to download from a non-GitHub host: ${url}`));
      return;
    }

    https
      .get(url, (response) => {
        if (
          response.statusCode >= HTTP_STATUS_REDIRECT_MIN &&
          response.statusCode <= HTTP_STATUS_REDIRECT_MAX &&
          response.headers.location
        ) {
          response.resume();
          const next = new URL(response.headers.location, url).toString();
          download(next, redirectCount + 1).then(resolve, reject);
          return;
        }

        if (response.statusCode !== HTTP_STATUS_OK) {
          response.resume();
          reject(new Error(`Download failed with status ${response.statusCode}: ${url}`));
          return;
        }

        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () => resolve(Buffer.concat(chunks)));
        response.on("error", reject);
      })
      .on("error", reject);
  });
}

async function main() {
  const packageJson = JSON.parse(
    fs.readFileSync(path.join(__dirname, "..", "package.json"), "utf8")
  );
  const version = packageJson.version;
  const archive = getArchiveName();
  const binDir = path.join(__dirname, "..", "bin");
  const tarballPath = path.join(binDir, `_${archive}`);
  const releaseUrl = `https://github.com/${REPO}/releases/download/v${version}`;

  console.log(`Downloading cortexmem v${version} for ${process.platform}-${process.arch}...`);
  console.log(`  ${releaseUrl}/${archive}`);

  const sums = (await download(`${releaseUrl}/${CHECKSUMS_FILE}`)).toString("utf8");
  const data = await download(`${releaseUrl}/${archive}`);
  verifyChecksum(data, archive, sums);
  console.log("Checksum verified.");

  fs.writeFileSync(tarballPath, data);
  try {
    console.log(ATTESTATION_MESSAGES[verifyAttestation(tarballPath)]);
    console.log("Extracting...");
    execFileSync("tar", ["xzf", tarballPath, "-C", binDir]);
  } finally {
    fs.unlinkSync(tarballPath);
  }

  const binaryPath = path.join(binDir, "cortexmem");
  fs.chmodSync(binaryPath, 0o755);

  console.log(`cortexmem v${version} installed successfully.`);
}

module.exports = { isAllowedUrl, verifyAttestation, verifyChecksum };

if (require.main === module) {
  main().catch((error) => {
    console.error(`Failed to install cortexmem: ${error.message}`);
    process.exit(1);
  });
}
