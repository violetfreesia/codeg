#!/usr/bin/env node
/**
 * One-click local macOS (Apple Silicon) release builder & GitHub publisher.
 *
 * Usage:
 *   node scripts/release-macos.mjs [options]
 *
 * Options:
 *   --version <ver>   Explicit version (e.g. 0.62.0-p.1). Defaults to auto-increment.
 *   --draft           Upload assets and keep the GitHub Release as a draft.
 *   --push            Push current branch to origin before creating the release.
 *   --skip-frontend   Reuse existing `out/` if its built CODEG_APP_VERSION matches the target version (otherwise rebuilds).
 *   --with-speech     Build/stage the local `codeg-speech` engine (requires cmake; skipped by default).
 *   --skip-speech     Skip building/staging `codeg-speech` (default).
 *   --allow-dirty     Allow running with uncommitted changes in the repo.
 *   --dry-run         Resolve version and changelog without building or uploading.
 *   -h, --help        Show this help text.
 *
 * Environment overrides:
 *   APPLE_SIGNING_IDENTITY          macOS codesign identity (default: "Codeg Local Sign")
 *   TAURI_SIGNING_PRIVATE_KEY_PATH  Updater minisign private key (default: ~/.tauri/codeg-private.key)
 *   TAURI_SIGNING_PRIVATE_KEY_PASSWORD  Key password (default: "")
 *   CODEG_RELEASE_REPO              GitHub repo slug (default: violetfreesia/codeg)
 */

import { execFileSync, spawnSync } from "node:child_process"
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs"
import { homedir, tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import process from "node:process"

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url))
const REPO_ROOT = resolve(SCRIPT_DIR, "..")
const SRC_TAURI = join(REPO_ROOT, "src-tauri")
const DEFAULT_REPO = process.env.CODEG_RELEASE_REPO || "violetfreesia/codeg"
const DEFAULT_SIGN_ID = process.env.APPLE_SIGNING_IDENTITY || "Codeg Local Sign"
const DEFAULT_KEY_PATH =
  process.env.TAURI_SIGNING_PRIVATE_KEY_PATH ||
  join(homedir(), ".tauri", "codeg-private.key")
const DEFAULT_KEY_PASS = process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? ""
const SPEECH_CACHE_ROOT = join(homedir(), ".cache", "codeg-speech")
const TARGET_TRIPLE = "aarch64-apple-darwin"

function log(msg) {
  console.log(`\x1b[36m==>\x1b[0m ${msg}`)
}

function warn(msg) {
  console.warn(`\x1b[33m[WARN]\x1b[0m ${msg}`)
}

function die(msg) {
  console.error(`\x1b[31m[ERROR]\x1b[0m ${msg}`)
  process.exit(1)
}

function parseArgs(argv) {
  const opts = {
    version: null,
    draft: false,
    push: false,
    skipFrontend: false,
    withSpeech: false,
    allowDirty: false,
    dryRun: false,
  }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    if (a === "-h" || a === "--help") {
      const src = readFileSync(fileURLToPath(import.meta.url), "utf8")
      const doc = src.match(/\/\*\*([\s\S]*?)\*\//)?.[1] ?? ""
      console.log(
        doc
          .split("\n")
          .map((l) => l.replace(/^\s*\* ?/, ""))
          .join("\n")
          .trim()
      )
      process.exit(0)
    } else if (a === "--version" && argv[i + 1]) {
      opts.version = argv[++i].trim().replace(/^v/, "")
    } else if (a.startsWith("--version=")) {
      opts.version = a.slice("--version=".length).trim().replace(/^v/, "")
    } else if (a === "--draft") {
      opts.draft = true
    } else if (a === "--push") {
      opts.push = true
    } else if (a === "--skip-frontend") {
      opts.skipFrontend = true
    } else if (a === "--with-speech") {
      opts.withSpeech = true
    } else if (a === "--skip-speech") {
      opts.withSpeech = false
    } else if (a === "--allow-dirty") {
      opts.allowDirty = true
    } else if (a === "--dry-run") {
      opts.dryRun = true
    } else {
      die(`Unknown argument: ${a} (use --help)`)
    }
  }
  return opts
}

function execText(cmd, args, options = {}) {
  return execFileSync(cmd, args, {
    cwd: REPO_ROOT,
    encoding: "utf8",
    ...options,
  }).trim()
}

function runInherited(cmd, args, options = {}) {
  const res = spawnSync(cmd, args, {
    cwd: REPO_ROOT,
    stdio: "inherit",
    ...options,
  })
  if (res.error) die(`${cmd} failed to start: ${res.error.message}`)
  if (res.status !== 0) {
    die(`Command failed (exit ${res.status}): ${cmd} ${args.join(" ")}`)
  }
}

function ghJson(args, input = null) {
  const res = execFileSync("gh", args, {
    cwd: REPO_ROOT,
    encoding: "utf8",
    maxBuffer: 20 * 1024 * 1024,
    env: {
      ...process.env,
      NO_COLOR: "1",
      CLICOLOR: "0",
      CLICOLOR_FORCE: "0",
      GH_FORCE_TTY: "",
    },
    input: input === null ? undefined : JSON.stringify(input),
  }).trim()
  return res ? JSON.parse(res) : null
}

function ensureHostIsArm64Mac() {
  if (process.platform !== "darwin" || process.arch !== "arm64") {
    die(
      `This script must run on an Apple Silicon macOS host (current: ${process.platform}/${process.arch}).`
    )
  }
}

function checkPrerequisites(opts) {
  log("1/7 Checking prerequisites (gh, signing identity, updater key, git)...")

  // GitHub CLI auth
  try {
    execFileSync("gh", ["auth", "status"], { stdio: "ignore" })
  } catch {
    die("GitHub CLI (`gh`) is not authenticated. Run `gh auth login` first.")
  }

  // Git clean check
  const dirty = execText("git", ["status", "--porcelain"])
  if (dirty && !opts.allowDirty) {
    die(
      `Working tree has uncommitted changes. Commit/stash first or pass --allow-dirty:\n${dirty}`
    )
  }

  // macOS codesign identity
  const identities = execText("security", ["find-identity", "-v", "-p", "codesigning"])
  if (!identities.includes(`"${DEFAULT_SIGN_ID}"`)) {
    die(
      `Codesigning identity "${DEFAULT_SIGN_ID}" not found in Keychain.\nAvailable:\n${identities}`
    )
  }

  // Tauri updater private key + pubkey match
  if (!existsSync(DEFAULT_KEY_PATH)) {
    die(
      `Tauri updater private key not found at ${DEFAULT_KEY_PATH}. Set TAURI_SIGNING_PRIVATE_KEY_PATH.`
    )
  }
  const pubPath = `${DEFAULT_KEY_PATH}.pub`
  if (existsSync(pubPath)) {
    const pubRaw = readFileSync(pubPath, "utf8").trim()
    const tauriConf = JSON.parse(
      readFileSync(join(SRC_TAURI, "tauri.conf.json"), "utf8")
    )
    const confPub = String(tauriConf?.plugins?.updater?.pubkey ?? "").trim()
    if (confPub && pubRaw !== confPub) {
      die(
        `Public key mismatch between ${pubPath} and src-tauri/tauri.conf.json plugins.updater.pubkey.`
      )
    }
  }

  // Verify HEAD exists on origin (required so GitHub tag target_commitish resolves)
  const headSha = execText("git", ["rev-parse", "HEAD"])
  const branch = execText("git", ["rev-parse", "--abbrev-ref", "HEAD"])
  let remoteHasHead = false
  try {
    const remoteBranches = execText("git", [
      "branch",
      "-r",
      "--contains",
      headSha,
    ])
    remoteHasHead = remoteBranches.includes("origin/")
  } catch {
    remoteHasHead = false
  }
  if (!remoteHasHead && !opts.dryRun) {
    if (opts.push) {
      log(`Pushing branch ${branch} (${headSha.slice(0, 7)}) to origin...`)
      runInherited("git", ["push", "origin", branch])
    } else {
      die(
        `HEAD (${headSha.slice(0, 7)}) is not pushed to origin yet. Push first (\`git push origin ${branch}\`) or pass \`--push\`.`
      )
    }
  }
  return { headSha, branch }
}

function listAllReleases() {
  const pages =
    ghJson([
      "api",
      "--paginate",
      "--slurp",
      `repos/${DEFAULT_REPO}/releases?per_page=100`,
    ]) ?? []
  return Array.isArray(pages) ? pages.flat() : []
}

function resolveVersionAndNotes(opts, releases) {
  log("2/7 Resolving release version and changelog...")
  const tauriConf = JSON.parse(
    readFileSync(join(SRC_TAURI, "tauri.conf.json"), "utf8")
  )
  const baseVersion = String(tauriConf.version || "")
    .trim()
    .replace(/-.*$/, "")
  if (!/^\d+\.\d+\.\d+$/.test(baseVersion)) {
    die(`Unexpected base version in src-tauri/tauri.conf.json: ${tauriConf.version}`)
  }

  let version = opts.version
  if (!version) {
    const prefix = `v${baseVersion}-p.`
    const nums = []

    const gitTags = execText("git", ["tag", "-l", `${prefix}*`])
      .split(/\r?\n/)
      .filter(Boolean)
    for (const t of gitTags) {
      const m = t.slice(prefix.length).match(/^(\d+)$/)
      if (m) nums.push(Number(m[1]))
    }

    for (const r of releases) {
      if (r.draft) continue
      const candidates = [
        r.tag_name,
        String(r.name || "").replace(/^codeg\s+/, ""),
      ]
      for (const c of candidates) {
        if (typeof c === "string" && c.startsWith(prefix)) {
          const m = c.slice(prefix.length).match(/^(\d+)$/)
          if (m) nums.push(Number(m[1]))
        }
      }
    }

    const next = (nums.length > 0 ? Math.max(...nums) : 0) + 1
    version = `${baseVersion}-p.${next}`
  }

  const tag = `v${version}`

  let prevTag = ""
  try {
    prevTag = execText(
      "git",
      ["describe", "--tags", "--abbrev=0", "--match", "v*-p.*"],
      { stdio: ["ignore", "pipe", "ignore"] }
    )
  } catch {
    prevTag = ""
  }

  const logArgs = prevTag
    ? ["log", "--no-merges", "--pretty=format:- %s (%h)", `${prevTag}..HEAD`]
    : ["log", "--no-merges", "-n", "15", "--pretty=format:- %s (%h)"]
  const changes = execText("git", logArgs)

  const notes = [
    `Private macOS arm64 build based on upstream \`v${baseVersion}\`.`,
    "",
    prevTag ? `### Changes since ${prevTag}` : "### Recent changes",
    changes || "- No commit messages.",
  ].join("\n")

  console.log(`    Version : ${version} (tag: ${tag})`)
  console.log(`    Notes   :\n${notes.split("\n").map((l) => `      ${l}`).join("\n")}`)
  return { version, tag, baseVersion, notes }
}

function prepareSpeechEngine(opts) {
  if (!opts.withSpeech) {
    log("3/7 Skipping local speech engine (default; pass --with-speech to include).")
    return null
  }
  const cacheKey = execText("node", [
    "src-tauri/scripts/build-speech.mjs",
    "--cache-key",
  ])
  const speechDir = join(SPEECH_CACHE_ROOT, `${TARGET_TRIPLE}-${cacheKey}`)
  const speechBin = join(speechDir, "codeg-speech")

  if (existsSync(speechBin) && statSync(speechBin).size > 0) {
    log(`3/7 Reusing cached codeg-speech (${cacheKey.slice(0, 12)})...`)
    return speechDir
  }

  log(`3/7 Building codeg-speech once and caching to ${speechDir}...`)
  mkdirSync(speechDir, { recursive: true })
  runInherited(
    "node",
    [
      "src-tauri/scripts/build-speech.mjs",
      "--target",
      TARGET_TRIPLE,
      "--out",
      speechDir,
    ],
    {
      env: {
        ...process.env,
        TRANSCRIBE_CMAKE_ARGS: "-DCMAKE_OSX_ARCHITECTURES=arm64 -DGGML_NATIVE=OFF",
      },
    }
  )
  return speechDir
}

function withStampedVersion(version, fn) {
  const trackedFiles = [
    join(REPO_ROOT, "package.json"),
    join(SRC_TAURI, "tauri.conf.json"),
    join(SRC_TAURI, "Cargo.toml"),
    join(SRC_TAURI, "Cargo.lock"),
  ]
  const originals = new Map(
    trackedFiles.map((p) => [p, readFileSync(p, "utf8")])
  )
  let restored = false
  const restore = () => {
    if (restored) return
    restored = true
    for (const [p, content] of originals) {
      writeFileSync(p, content, "utf8")
    }
  }

  const onSignal = (sig) => {
    restore()
    process.exit(sig === "SIGINT" ? 130 : 143)
  }
  process.once("exit", restore)
  process.once("SIGINT", onSignal)
  process.once("SIGTERM", onSignal)

  try {
    // package.json
    const pkgPath = join(REPO_ROOT, "package.json")
    const pkg = JSON.parse(originals.get(pkgPath))
    pkg.version = version
    writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + "\n", "utf8")

    // src-tauri/tauri.conf.json (disable beforeBuildCommand — we run frontend + sidecars explicitly)
    const confPath = join(SRC_TAURI, "tauri.conf.json")
    const conf = JSON.parse(originals.get(confPath))
    conf.version = version
    if (conf.build) conf.build.beforeBuildCommand = ""
    if (conf.bundle) conf.bundle.createUpdaterArtifacts = true
    writeFileSync(confPath, JSON.stringify(conf, null, 2) + "\n", "utf8")

    // src-tauri/Cargo.toml — stamp ONLY root [package].version to preserve
    // Cargo fingerprints for all 14+ workspace sub-crates and sidecars.
    const cargoPath = join(SRC_TAURI, "Cargo.toml")
    const cargo = originals.get(cargoPath)
    const updatedCargo = cargo.replace(
      /(\[package\][\s\S]*?\n)(?:version\.workspace\s*=\s*true|version\s*=\s*"[^"]+")/,
      `$1version = "${version}"`
    )
    if (updatedCargo === cargo) {
      die("Failed to stamp [package].version in src-tauri/Cargo.toml")
    }
    writeFileSync(cargoPath, updatedCargo, "utf8")

    return fn()
  } finally {
    process.off("exit", restore)
    process.off("SIGINT", onSignal)
    process.off("SIGTERM", onSignal)
    restore()
  }
}

/**
 * Detect the CODEG_APP_VERSION inlined into an existing `out/` static export.
 * Returns the version string if found, or null when missing/unrecognized.
 */
function readBuiltFrontendVersion(outDir) {
  if (!existsSync(join(outDir, "index.html"))) return null
  const chunksDir = join(outDir, "_next", "static", "chunks")
  if (!existsSync(chunksDir)) return null
  const swVersionPattern =
    /navigator\.serviceWorker\.register\([^;{]*?["'](\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)["']/
  for (const entry of readdirSync(chunksDir)) {
    if (!entry.endsWith(".js")) continue
    const content = readFileSync(join(chunksDir, entry), "utf8")
    const match = content.match(swVersionPattern)
    if (match) return match[1]
  }
  return null
}

function buildAndSign(version, speechDir, opts) {
  const signingPrivateKey =
    process.env.TAURI_SIGNING_PRIVATE_KEY ||
    readFileSync(DEFAULT_KEY_PATH, "utf8").trim()
  const buildEnv = {
    ...process.env,
    NODE_OPTIONS: [
      process.env.NODE_OPTIONS || "",
      "--no-experimental-webstorage",
    ]
      .filter(Boolean)
      .join(" "),
    APPLE_SIGNING_IDENTITY: DEFAULT_SIGN_ID,
    TAURI_SIGNING_PRIVATE_KEY: signingPrivateKey,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: DEFAULT_KEY_PASS,
  }

  const outDir = join(REPO_ROOT, "out")
  let shouldBuildFrontend = !opts.skipFrontend
  if (opts.skipFrontend) {
    const builtVersion = readBuiltFrontendVersion(outDir)
    if (builtVersion === version) {
      log(
        `4/7 Skipping frontend build (--skip-frontend), reusing existing out/ (version ${builtVersion})...`
      )
    } else {
      warn(
        builtVersion
          ? `Ignoring --skip-frontend: existing out/ was built for ${builtVersion}, but target release is ${version}. Rebuilding frontend...`
          : `Ignoring --skip-frontend: could not verify built frontend version in out/ (expected ${version}). Rebuilding frontend...`
      )
      shouldBuildFrontend = true
    }
  }

  if (shouldBuildFrontend) {
    log("4/7 Building static frontend (`pnpm build`)...")
    runInherited("pnpm", ["build"], { env: buildEnv })
    const builtVersion = readBuiltFrontendVersion(outDir)
    if (builtVersion && builtVersion !== version) {
      die(
        `Frontend build version mismatch: out/ has ${builtVersion}, expected ${version}.`
      )
    }
  }

  log("5/7 Staging sidecars and signing codeg-computer-helper.app...")
  const sidecarArgs = ["tauri:prepare-sidecars"]
  if (speechDir) {
    sidecarArgs.push("--speech-from", speechDir)
  }
  runInherited("pnpm", sidecarArgs, { env: buildEnv })

  const helperApp = join(SRC_TAURI, "binaries", "codeg-computer-helper.app")
  if (existsSync(helperApp)) {
    runInherited("codesign", [
      "--force",
      "--deep",
      "--options",
      "runtime",
      "--timestamp",
      "--sign",
      DEFAULT_SIGN_ID,
      helperApp,
    ])
  }

  log("6/7 Building and signing macOS app, dmg, and updater tarball...")
  runInherited("pnpm", ["tauri", "build", "--bundles", "app,dmg"], {
    env: {
      ...buildEnv,
      CODEG_SKIP_SIDECAR: "1",
    },
  })

  const bundleDir = join(SRC_TAURI, "target", "release", "bundle")
  const appPath = join(bundleDir, "macos", "codeg.app")
  const tarPath = join(bundleDir, "macos", "codeg.app.tar.gz")
  const sigPath = join(bundleDir, "macos", "codeg.app.tar.gz.sig")
  const dmgPath = join(bundleDir, "dmg", `codeg_${version}_aarch64.dmg`)

  for (const p of [appPath, tarPath, sigPath, dmgPath]) {
    if (!existsSync(p)) {
      die(`Expected build artifact not found: ${p}`)
    }
  }

  log("Verifying signed codeg.app...")
  runInherited("codesign", ["--verify", "--deep", "--strict", appPath])

  pruneStaleReleaseArtifacts(version)

  return { appPath, tarPath, sigPath, dmgPath }
}

/**
 * Stamping `[package].version` creates a fresh Cargo metadata hash for `codeg`
 * on every release (~1 GiB per release in `target/release/build/codeg/`).
 *
 * Safely prune only truly superseded caches:
 *   - Group `<profile>/build/<pkg>/<hash>` by full Cargo fingerprint identity
 *     `(unit, path, target, profile, compile_kind, config, rustflags, rustc, features)`
 *     so sibling host-vs-target or feature/profile variants NEVER evict each other.
 *   - NEVER delete `run-build-script-*` dirs (Cargo writes 0/0/0/"" for all build-script
 *     runs; deleting a sibling run triggers a 400+ crate cascade rebuild on next release).
 *   - Prune both `target/release` and `target/aarch64-apple-darwin/release`, plus duplicate
 *     `s-*` incremental session dirs in `target/debug/incremental` (keeping hottest session).
 *   - Drop previous version DMGs.
 */
function pruneStaleReleaseArtifacts(currentVersion) {
  const targetRoot = join(SRC_TAURI, "target")
  let removed = 0

  let releaseIncDisabled = false
  try {
    const cfgPath = join(homedir(), ".cargo", "config.toml")
    if (existsSync(cfgPath)) {
      const raw = readFileSync(cfgPath, "utf8")
      const relBlock = raw.match(/\[profile\.release\]([\s\S]*?)(?:\n\[|$)/)?.[1] ?? ""
      releaseIncDisabled = /^\s*incremental\s*=\s*false\b/m.test(relBlock)
    }
  } catch {
    /* ignore */
  }

  const releaseRoots = [
    join(targetRoot, "release"),
    join(targetRoot, TARGET_TRIPLE, "release"),
  ]

  for (const releaseDir of releaseRoots) {
    if (!existsSync(releaseDir)) continue

    const buildDir = join(releaseDir, "build")
    if (existsSync(buildDir)) {
      for (const pkgEntry of readdirSync(buildDir, { withFileTypes: true })) {
        if (!pkgEntry.isDirectory()) continue
        const pkgPath = join(buildDir, pkgEntry.name)
        const groups = new Map()
        for (const hashEntry of readdirSync(pkgPath, { withFileTypes: true })) {
          if (!hashEntry.isDirectory()) continue
          const hashPath = join(pkgPath, hashEntry.name)
          const fpDir = join(hashPath, "fingerprint")
          if (!existsSync(fpDir)) continue
          const jsonFile = readdirSync(fpDir).find((f) => f.endsWith(".json"))
          if (!jsonFile) continue
          const unitName = jsonFile.slice(0, -5)
          if (unitName.startsWith("run-build-script-")) continue

          let mtimeMs = 0
          for (const name of ["invoked.timestamp", jsonFile]) {
            const p = join(fpDir, name)
            if (existsSync(p)) mtimeMs = Math.max(mtimeMs, statSync(p).mtimeMs)
          }
          let meta
          try {
            meta = JSON.parse(readFileSync(join(fpDir, jsonFile), "utf8"))
          } catch {
            continue
          }
          const features =
            typeof meta.features === "string"
              ? meta.features
              : Array.isArray(meta.features)
                ? JSON.stringify(meta.features)
                : ""
          const depsKey = Array.isArray(meta.deps)
            ? meta.deps
                .map((d) => (Array.isArray(d) ? `${d[1]}:${d[3]}` : String(d)))
                .sort()
                .join(",")
            : ""
          const outDir = join(hashPath, "out")
          const outEntries = existsSync(outDir) ? readdirSync(outDir) : []
          const hasCodegenArtifact = outEntries.some(
            (f) =>
              f.endsWith(".rlib") ||
              f.endsWith(".dylib") ||
              f.endsWith(".so") ||
              (!f.endsWith(".rmeta") && !f.endsWith(".d"))
          )
          const key = [
            unitName,
            String(meta.path ?? ""),
            String(meta.target ?? ""),
            String(meta.profile ?? ""),
            String(meta.compile_kind ?? ""),
            String(meta.config ?? ""),
            JSON.stringify(meta.rustflags ?? []),
            String(meta.rustc ?? ""),
            features,
            hasCodegenArtifact ? "codegen" : "meta",
            depsKey,
          ].join("::")
          const list = groups.get(key) ?? []
          list.push({ path: hashPath, mtimeMs })
          groups.set(key, list)
        }
        for (const list of groups.values()) {
          if (list.length <= 1) continue
          list.sort((a, b) => b.mtimeMs - a.mtimeMs)
          for (const stale of list.slice(1)) {
            rmSync(stale.path, { recursive: true, force: true })
            removed += 1
          }
        }
      }
    }

    const incDir = join(releaseDir, "incremental")
    if (existsSync(incDir)) {
      if (releaseIncDisabled) {
        rmSync(incDir, { recursive: true, force: true })
        removed += 1
      } else {
        const crateGroups = new Map()
        for (const entry of readdirSync(incDir, { withFileTypes: true })) {
          if (!entry.isDirectory()) continue
          const idx = entry.name.lastIndexOf("-")
          if (idx <= 0) continue
          const crateName = entry.name.slice(0, idx)
          const full = join(incDir, entry.name)
          const list = crateGroups.get(crateName) ?? []
          list.push({ path: full, mtimeMs: statSync(full).mtimeMs })
          crateGroups.set(crateName, list)
        }
        for (const list of crateGroups.values()) {
          list.sort((a, b) => b.mtimeMs - a.mtimeMs)
          for (const stale of list.slice(1)) {
            rmSync(stale.path, { recursive: true, force: true })
            removed += 1
          }
          const kept = list[0]
          if (kept) {
            const sessions = readdirSync(kept.path, { withFileTypes: true })
              .filter((d) => d.isDirectory() && d.name.startsWith("s-"))
              .map((d) => {
                const p = join(kept.path, d.name)
                return { path: p, mtimeMs: statSync(p).mtimeMs }
              })
              .sort((a, b) => b.mtimeMs - a.mtimeMs)
            for (const oldSession of sessions.slice(1)) {
              rmSync(oldSession.path, { recursive: true, force: true })
              removed += 1
            }
          }
        }
      }
    }
  }

  // Also trim duplicate `s-*` session dirs inside `target/debug/incremental`
  // (keeps hottest incremental caches intact while preventing 2x disk bloat).
  const debugIncDir = join(targetRoot, "debug", "incremental")
  if (existsSync(debugIncDir)) {
    for (const entry of readdirSync(debugIncDir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue
      const full = join(debugIncDir, entry.name)
      const sessions = readdirSync(full, { withFileTypes: true })
        .filter((d) => d.isDirectory() && d.name.startsWith("s-"))
        .map((d) => {
          const p = join(full, d.name)
          return { path: p, mtimeMs: statSync(p).mtimeMs }
        })
        .sort((a, b) => b.mtimeMs - a.mtimeMs)
      for (const oldSession of sessions.slice(1)) {
        rmSync(oldSession.path, { recursive: true, force: true })
        removed += 1
      }
    }
  }

  const dmgDir = join(targetRoot, "release", "bundle", "dmg")
  const keepDmgName = `codeg_${currentVersion}_aarch64.dmg`
  if (existsSync(dmgDir)) {
    for (const f of readdirSync(dmgDir)) {
      if (f.endsWith(".dmg") && f !== keepDmgName) {
        rmSync(join(dmgDir, f), { force: true })
        removed += 1
      }
    }
  }

  if (removed > 0) {
    log(`Pruned ${removed} stale cache entries from src-tauri/target.`)
  }
}

function uploadAsset(uploadUrlTemplate, releaseId, existingAssets, filePath, assetName, contentType) {
  const existing = existingAssets.find((a) => a.name === assetName)
  if (existing) {
    execFileSync("gh", [
      "api",
      "--method",
      "DELETE",
      `repos/${DEFAULT_REPO}/releases/assets/${existing.id}`,
    ])
  }
  const uploadBase = uploadUrlTemplate.replace(/\{[^}]*\}$/, "")
  const url = `${uploadBase}?name=${encodeURIComponent(assetName)}`
  const token = execText("gh", ["auth", "token"])
  const res = spawnSync(
    "curl",
    [
      "-fsSL",
      "-X",
      "POST",
      "-H",
      `Authorization: Bearer ${token}`,
      "-H",
      `Content-Type: ${contentType}`,
      "--data-binary",
      `@${filePath}`,
      url,
    ],
    { encoding: "utf8" }
  )
  if (res.status !== 0) {
    die(
      `Failed to upload asset ${assetName} to release #${releaseId}: ${res.stderr || res.stdout}`
    )
  }
  console.log(`    Uploaded ${assetName} (${(statSync(filePath).size / 1024 / 1024).toFixed(2)} MiB)`)
}

function publishToGitHub({ version, tag, notes, headSha }, artifacts, releases, opts) {
  log(`7/7 Uploading artifacts to GitHub Release (${tag})...`)

  const existingDraft = releases.find(
    (r) => r.draft && (r.tag_name === tag || r.name === `codeg ${tag}`)
  )
  let release
  if (existingDraft) {
    release = ghJson(
      [
        "api",
        "--method",
        "PATCH",
        `repos/${DEFAULT_REPO}/releases/${existingDraft.id}`,
        "--input",
        "-",
      ],
      {
        tag_name: tag,
        target_commitish: headSha,
        name: `codeg ${tag}`,
        body: notes,
        draft: true,
        prerelease: false,
      }
    )
    console.log(`    Reusing draft release #${release.id}`)
  } else {
    release = ghJson(
      ["api", "--method", "POST", `repos/${DEFAULT_REPO}/releases`, "--input", "-"],
      {
        tag_name: tag,
        target_commitish: headSha,
        name: `codeg ${tag}`,
        body: notes,
        draft: true,
        prerelease: false,
      }
    )
    console.log(`    Created draft release #${release.id}`)
  }

  // Drop any stale non-macOS assets left on a reused draft release
  const existingAssets = release.assets || []
  for (const stale of existingAssets) {
    if (stale.name.endsWith(".exe") || stale.name.endsWith(".exe.sig")) {
      execFileSync("gh", [
        "api",
        "--method",
        "DELETE",
        `repos/${DEFAULT_REPO}/releases/assets/${stale.id}`,
      ])
    }
  }

  const stageDir = join(tmpdir(), `codeg-release-${version}-${Date.now()}`)
  mkdirSync(stageDir, { recursive: true })
  try {
    const tarName = "codeg_aarch64.app.tar.gz"
    const sigName = "codeg_aarch64.app.tar.gz.sig"
    const dmgName = `codeg_${version}_aarch64.dmg`
    const latestPath = join(stageDir, "latest.json")

    const signature = readFileSync(artifacts.sigPath, "utf8").trim()
    const downloadUrl = `https://github.com/${DEFAULT_REPO}/releases/download/${tag}/${tarName}`
    const platformEntry = { signature, url: downloadUrl }
    const latestJson = {
      version,
      notes,
      pub_date: new Date().toISOString(),
      platforms: {
        "darwin-aarch64": platformEntry,
        "darwin-aarch64-app": platformEntry,
      },
    }
    writeFileSync(latestPath, JSON.stringify(latestJson, null, 2) + "\n", "utf8")

    const tarStaged = join(stageDir, tarName)
    const sigStaged = join(stageDir, sigName)
    copyFileSync(artifacts.tarPath, tarStaged)
    copyFileSync(artifacts.sigPath, sigStaged)

    uploadAsset(
      release.upload_url,
      release.id,
      existingAssets,
      tarStaged,
      tarName,
      "application/gzip"
    )
    uploadAsset(
      release.upload_url,
      release.id,
      existingAssets,
      sigStaged,
      sigName,
      "text/plain"
    )
    uploadAsset(
      release.upload_url,
      release.id,
      existingAssets,
      artifacts.dmgPath,
      dmgName,
      "application/octet-stream"
    )
    uploadAsset(
      release.upload_url,
      release.id,
      existingAssets,
      latestPath,
      "latest.json",
      "application/json"
    )
  } finally {
    rmSync(stageDir, { recursive: true, force: true })
  }

  if (opts.draft) {
    log(`Done (kept as draft): ${release.html_url}`)
    return release
  }

  const published = ghJson(
    [
      "api",
      "--method",
      "PATCH",
      `repos/${DEFAULT_REPO}/releases/${release.id}`,
      "--input",
      "-",
    ],
    {
      tag_name: tag,
      target_commitish: headSha,
      draft: false,
      prerelease: false,
      make_latest: "true",
    }
  )

  // Fetch the newly created tag locally so subsequent runs see it via `git describe`
  try {
    execFileSync("git", ["fetch", "origin", `refs/tags/${tag}:refs/tags/${tag}`], {
      cwd: REPO_ROOT,
      stdio: "ignore",
    })
  } catch {
    /* non-fatal */
  }

  log(`Published ${tag} successfully!`)
  console.log(`    Release : ${published.html_url}`)
  console.log(
    `    Updater : https://github.com/${DEFAULT_REPO}/releases/latest/download/latest.json`
  )
  return published
}

function main() {
  ensureHostIsArm64Mac()
  const opts = parseArgs(process.argv.slice(2))
  const { headSha } = checkPrerequisites(opts)
  const releases = listAllReleases()
  const meta = resolveVersionAndNotes(opts, releases)

  if (opts.dryRun) {
    log("Dry run complete; no build or upload performed.")
    return
  }

  const speechDir = prepareSpeechEngine(opts)
  const artifacts = withStampedVersion(meta.version, () =>
    buildAndSign(meta.version, speechDir, opts)
  )
  publishToGitHub({ ...meta, headSha }, artifacts, releases, opts)
}

main()
