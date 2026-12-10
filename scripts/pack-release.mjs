import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, lstatSync, mkdirSync, mkdtempSync, readFileSync,
  renameSync, rmSync, rmdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const root = fileURLToPath(new URL('../', import.meta.url));
const atRoot = (path) => join(root, path);
const jsonVersion = (path) => JSON.parse(readFileSync(atRoot(path), 'utf8')).version;
const stableVersion = /^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$/u;

function releaseVersion(tag) {
  const manifest = readFileSync(atRoot('console/src-tauri/Cargo.toml'), 'utf8');
  const packageSection = manifest.split(/^\[package\][ \t]*\r?$/mu)[1]?.split(/^\[/mu)[0];
  const cargoVersion = packageSection?.match(/^version[ \t]*=[ \t]*"([^"]+)"[ \t]*(?:#.*)?\r?$/mu)?.[1];
  const npmVersion = jsonVersion('console/package.json');
  const tauriVersion = jsonVersion('console/src-tauri/tauri.conf.json');

  // RegExp $ also matches before a final newline. Match the entire input explicitly.
  if (typeof npmVersion !== 'string' || stableVersion.exec(npmVersion)?.[0] !== npmVersion ||
      npmVersion !== cargoVersion || npmVersion !== tauriVersion) {
    throw new Error("Expected the same stable SemVer in package.json, Cargo.toml and tauri.conf.json " +
      "(npm=" + npmVersion + ", Cargo=" + cargoVersion + ", Tauri=" + tauriVersion + ")");
  }
  const expectedTag = "v" + npmVersion;
  if (tag !== undefined && tag !== expectedTag) {
    throw new Error("Expected tag " + expectedTag + " (stable SemVer vX.Y.Z), got " + JSON.stringify(tag));
  }
  return expectedTag;
}

function verifyWindowsX64(path) {
  const binary = readFileSync(path);
  const offset = binary.length >= 64 ? binary.readUInt32LE(0x3c) : 0;
  if (offset < 64 || offset + 6 > binary.length ||
      binary.readUInt16LE(0) !== 0x5a4d ||
      binary.readUInt32LE(offset) !== 0x4550 || binary.readUInt16LE(offset + 4) !== 0x8664) {
    throw new Error("Expected a Windows x64 PE executable at " + path);
  }
}

// Use the Windows PowerShell 5.1 ZIP API to write exact entry names, including Chinese names.
const zipCommand = String.raw`
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$plan = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
$zip = [IO.Compression.ZipFile]::Open($plan.archive, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($entry in $plan.entries) {
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $zip, $entry.source, $entry.name, [IO.Compression.CompressionLevel]::Optimal
        ) | Out-Null
    }
} finally {
    $zip.Dispose()
}
`;

async function pack(tag, output) {
  if (process.platform !== 'win32') {
    throw new Error('The portable ZIP is built on Windows.');
  }
  const exe = atRoot('console/src-tauri/target/release/remote-stream-console.exe');
  const files = [
    [exe, 'remote-stream-console.exe'],
    ...[
      'console/scripts/remote-action.ps1',
      'console/scripts/install-tasks.ps1',
      'console/config.example.json',
      '启动远程.bat',
      '停止远程.bat',
      'LICENSE',
      'SECURITY.md',
      'THIRD_PARTY_NOTICES.md',
      'README.md',
      'README.zh-CN.md',
      'CHANGELOG.md',
    ].map((name) => [atRoot(name), name]),
  ];
  for (const [source] of files) {
    if (!lstatSync(source).isFile()) {
      throw new Error("Expected a regular release file at " + source);
    }
  }
  // 第三方许可声明必须随包分发，且不能是空文件
  if (lstatSync(atRoot('THIRD_PARTY_NOTICES.md')).size === 0) {
    throw new Error("THIRD_PARTY_NOTICES.md must not be empty");
  }
  verifyWindowsX64(exe);

  mkdirSync(output, { recursive: true });
  const staging = mkdtempSync(join(output, '.pack-'));
  const zipName = "stream-relay-console-" + tag + "-windows-x64-portable.zip";
  const archive = join(staging, zipName);
  const sums = join(staging, 'SHA256SUMS.txt');
  try {
    const plan = { archive, entries: files.map(([source, name]) => ({ source, name })) };
    const powershell = join(process.env.SystemRoot ?? 'C:/Windows',
      'System32/WindowsPowerShell/v1.0/powershell.exe');
    const result = spawnSync(powershell, [
      '-NoLogo', '-NoProfile', '-NonInteractive', '-EncodedCommand',
      Buffer.from(zipCommand, 'utf16le').toString('base64'),
    ], { input: JSON.stringify(plan), timeout: 120_000, windowsHide: true, encoding: 'utf8' });
    if (result.error || result.status !== 0) {
      throw new Error("ZIP creation failed: " + (result.error ?? result.stderr ?? result.status));
    }

    const hash = createHash('sha256');
    for await (const chunk of createReadStream(archive)) {
      hash.update(chunk);
    }
    writeFileSync(sums, hash.digest('hex') + "  " + zipName + "\n", 'utf8');
    renameSync(archive, join(output, zipName));
    renameSync(sums, join(output, 'SHA256SUMS.txt'));
    console.log(join(output, zipName));
  } finally {
    rmSync(archive, { force: true });
    rmSync(sums, { force: true });
    rmdirSync(staging);
  }
}

try {
  const { values } = parseArgs({ options: {
    tag: { type: 'string' },
    check: { type: 'boolean' },
    'out-dir': { type: 'string' },
  } });
  const tag = releaseVersion(values.tag);
  if (values.check) {
    console.log("Release version verified: " + tag);
  } else {
    await pack(tag, values['out-dir'] === undefined ? atRoot('dist/release') : resolve(values['out-dir']));
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
