'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const DEFAULT_POLICY_PATH = 'test-sources/harness/supply-chain/policy.json';
const DEFAULT_OUTPUT_DIRECTORY = 'artifacts/supply-chain';
const CRATES_IO_PURL_SOURCE = 'registry+https://github.com/rust-lang/crates.io-index';
const SPARSE_CRATES_IO_PURL_SOURCE = 'registry+https://index.crates.io/';

function compareText(left, right) {
  if (left < right) {
    return -1;
  }
  return left > right ? 1 : 0;
}

function isWithin(parent, candidate) {
  const relative = path.relative(parent, candidate);
  return relative === '' || (!relative.startsWith(`..${path.sep}`) && relative !== '..' && !path.isAbsolute(relative));
}

function displayManifestPath(manifestPath, workspaceRoot, source) {
  const absoluteManifest = path.resolve(manifestPath);
  if (isWithin(workspaceRoot, absoluteManifest)) {
    return path.relative(workspaceRoot, absoluteManifest).split(path.sep).join('/');
  }
  if (source === CRATES_IO_PURL_SOURCE || source === SPARSE_CRATES_IO_PURL_SOURCE) {
    const marker = `${path.sep}registry${path.sep}src${path.sep}`;
    const markerIndex = absoluteManifest.indexOf(marker);
    if (markerIndex !== -1) {
      const afterSourceDirectory = absoluteManifest.slice(markerIndex + marker.length).split(path.sep).slice(1);
      return `<cargo-registry>/${afterSourceDirectory.join('/')}`;
    }
  }
  return absoluteManifest.split(path.sep).join('/');
}

function parseLockSources(lockText) {
  const sources = [];
  for (const line of lockText.split(/\r?\n/u)) {
    const match = /^source\s*=\s*"([^"]+)"\s*$/u.exec(line);
    if (match) {
      sources.push(match[1]);
    }
  }
  return [...new Set(sources)].sort(compareText);
}

function duplicateVersionFindings(packages, allowedDuplicateVersions) {
  const versionsByName = new Map();
  for (const cargoPackage of packages) {
    const versions = versionsByName.get(cargoPackage.name) || new Set();
    versions.add(cargoPackage.version);
    versionsByName.set(cargoPackage.name, versions);
  }

  const findings = [];
  for (const [name, versionSet] of versionsByName) {
    const versions = [...versionSet].sort(compareText);
    if (versions.length < 2) {
      continue;
    }
    const allowed = [...(allowedDuplicateVersions[name] || [])].sort(compareText);
    if (JSON.stringify(versions) !== JSON.stringify(allowed)) {
      findings.push(`unexpected duplicate versions for ${name}: ${versions.join(', ')}`);
    }
  }
  return findings.sort(compareText);
}

function packagePurl(cargoPackage) {
  if (cargoPackage.source === CRATES_IO_PURL_SOURCE || cargoPackage.source === SPARSE_CRATES_IO_PURL_SOURCE) {
    return `pkg:cargo/${encodeURIComponent(cargoPackage.name)}@${encodeURIComponent(cargoPackage.version)}`;
  }
  return undefined;
}

function inspect(metadata, lockText, policy, workspaceRoot) {
  const memberIds = new Set(metadata.workspace_members);
  const findings = [];
  const packages = metadata.packages.map((cargoPackage) => {
    const workspaceMember = memberIds.has(cargoPackage.id);
    const absoluteManifest = path.resolve(cargoPackage.manifest_path);
    const source = cargoPackage.source || 'path+workspace';
    const licenseFile = cargoPackage.license_file
      ? displayManifestPath(cargoPackage.license_file, workspaceRoot, cargoPackage.source)
      : null;
    let license = cargoPackage.license || (licenseFile ? `License file: ${licenseFile}` : null);
    let licenseBasis = cargoPackage.license ? 'declared' : (licenseFile ? 'license-file' : null);

    if (!license && workspaceMember && isWithin(workspaceRoot, absoluteManifest)) {
      license = policy.workspaceLicenseIntent;
      licenseBasis = 'workspace-intent';
    }
    if (!license) {
      findings.push(`missing license for ${cargoPackage.name} ${cargoPackage.version}`);
    }
    if (workspaceMember && policy.requireWorkspacePublishFalse
      && (!Array.isArray(cargoPackage.publish) || cargoPackage.publish.length !== 0)) {
      findings.push(`workspace package is publishable before release approval: ${cargoPackage.name} ${cargoPackage.version}`);
    }

    if (cargoPackage.source && cargoPackage.source.startsWith('git+')) {
      findings.push(`git source is not allowed for ${cargoPackage.name} ${cargoPackage.version}: ${cargoPackage.source}`);
    } else if (cargoPackage.source && !policy.allowedRegistrySources.includes(cargoPackage.source)) {
      findings.push(`unapproved package source for ${cargoPackage.name} ${cargoPackage.version}: ${cargoPackage.source}`);
    } else if (!cargoPackage.source && !isWithin(workspaceRoot, absoluteManifest)) {
      findings.push(`path package is outside workspace for ${cargoPackage.name} ${cargoPackage.version}: ${absoluteManifest}`);
    } else if (!cargoPackage.source && !workspaceMember) {
      findings.push(`unexpected non-member path package for ${cargoPackage.name} ${cargoPackage.version}: ${absoluteManifest}`);
    }

    return {
      name: cargoPackage.name,
      version: cargoPackage.version,
      source,
      license,
      licenseBasis,
      licenseIsExpression: Boolean(cargoPackage.license) || licenseBasis === 'workspace-intent',
      manifestPath: displayManifestPath(cargoPackage.manifest_path, workspaceRoot, cargoPackage.source),
      workspaceMember,
      purl: packagePurl(cargoPackage),
    };
  });

  packages.sort((left, right) =>
    compareText(left.name, right.name) || compareText(left.version, right.version) || compareText(left.source, right.source),
  );
  findings.push(...duplicateVersionFindings(packages, policy.allowedDuplicateVersions));

  const lockSources = parseLockSources(lockText);
  for (const source of lockSources) {
    if (source.startsWith('git+')) {
      findings.push(`Cargo.lock contains disallowed git source: ${source}`);
    } else if (!policy.allowedLockSources.includes(source)) {
      findings.push(`Cargo.lock contains unapproved source: ${source}`);
    }
  }

  return { packages, lockSources, findings: [...new Set(findings)].sort(compareText) };
}

function buildSbom(result, policy) {
  return {
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    serialNumber: null,
    version: 1,
    metadata: {
      tools: [{ vendor: 'Steam Content SDK', name: 'offline-supply-chain-inventory' }],
      properties: [
        { name: 'inventory:mode', value: 'cargo metadata --offline --locked' },
        { name: 'inventory:vulnerability-audit', value: 'not-performed' },
        { name: 'inventory:workspace-license-intent', value: policy.workspaceLicenseIntent },
        { name: 'inventory:workspace-license-intent-reference', value: policy.workspaceLicenseIntentReference },
      ],
    },
    components: result.packages.map((cargoPackage) => {
      const component = {
        type: 'library',
        'bom-ref': `${cargoPackage.name}@${cargoPackage.version}|${cargoPackage.source}`,
        name: cargoPackage.name,
        version: cargoPackage.version,
        scope: 'required',
        licenses: [cargoPackage.licenseIsExpression
          ? { expression: cargoPackage.license }
          : { license: { name: cargoPackage.license } }],
        properties: [
          { name: 'cargo:source', value: cargoPackage.source },
          { name: 'cargo:manifest-path', value: cargoPackage.manifestPath },
          { name: 'cargo:workspace-member', value: String(cargoPackage.workspaceMember) },
          { name: 'cargo:license-basis', value: cargoPackage.licenseBasis },
        ],
      };
      if (cargoPackage.purl) {
        component.purl = cargoPackage.purl;
      }
      return component;
    }),
  };
}

function buildLicenseReport(result, policy) {
  const workspaceCount = result.packages.filter((cargoPackage) => cargoPackage.workspaceMember).length;
  const lines = [
    '# Offline Dependency And License Inventory',
    '',
    'Generated deterministically from `cargo metadata --offline --locked` and `Cargo.lock`.',
    'This is a dependency and license inventory, not a vulnerability audit or legal approval.',
    '',
    `- Packages: ${result.packages.length}`,
    `- Workspace packages: ${workspaceCount}`,
    `- External packages: ${result.packages.length - workspaceCount}`,
    `- Findings: ${result.findings.length}`,
    `- Workspace license intent: ${policy.workspaceLicenseIntent} (${policy.workspaceLicenseIntentReference})`,
    `- Cargo.lock sources: ${result.lockSources.join(', ') || 'none'}`,
    '',
    '| Package | Version | Source | License | Basis | Manifest |',
    '|---|---|---|---|---|---|',
  ];
  for (const cargoPackage of result.packages) {
    lines.push(
      `| ${cargoPackage.name} | ${cargoPackage.version} | ${cargoPackage.source} | ${cargoPackage.license} | ${cargoPackage.licenseBasis} | ${cargoPackage.manifestPath} |`,
    );
  }
  lines.push('', '## Findings', '');
  if (result.findings.length === 0) {
    lines.push('No policy findings.');
  } else {
    lines.push(...result.findings.map((finding) => `- ${finding}`));
  }
  lines.push('');
  return `${lines.join('\n')}\n`;
}

function writeAtomic(filePath, contents) {
  const temporaryPath = `${filePath}.tmp`;
  fs.writeFileSync(temporaryPath, contents, 'utf8');
  fs.renameSync(temporaryPath, filePath);
}

function run(options = {}) {
  const workspaceRoot = path.resolve(options.workspaceRoot || process.cwd());
  const policyPath = path.resolve(workspaceRoot, options.policyPath || DEFAULT_POLICY_PATH);
  const outputDirectory = path.resolve(workspaceRoot, options.outputDirectory || DEFAULT_OUTPUT_DIRECTORY);
  const policy = JSON.parse(fs.readFileSync(policyPath, 'utf8'));
  const metadataResult = spawnSync(
    'cargo',
    ['metadata', '--offline', '--locked', '--format-version', '1'],
    { cwd: workspaceRoot, encoding: 'utf8' },
  );
  if (metadataResult.error) {
    throw metadataResult.error;
  }
  if (metadataResult.status !== 0) {
    throw new Error(`cargo metadata failed:\n${metadataResult.stderr.trim()}`);
  }

  const metadata = JSON.parse(metadataResult.stdout);
  const lockText = fs.readFileSync(path.join(workspaceRoot, 'Cargo.lock'), 'utf8');
  const result = inspect(metadata, lockText, policy, workspaceRoot);
  fs.mkdirSync(outputDirectory, { recursive: true });
  writeAtomic(path.join(outputDirectory, 'sbom.cdx.json'), `${JSON.stringify(buildSbom(result, policy), null, 2)}\n`);
  writeAtomic(path.join(outputDirectory, 'licenses.md'), buildLicenseReport(result, policy));

  const workspaceCount = result.packages.filter((cargoPackage) => cargoPackage.workspaceMember).length;
  process.stdout.write(
    `supply-chain inventory: ${result.packages.length} packages (${workspaceCount} workspace, ${result.packages.length - workspaceCount} external), ${result.findings.length} findings\n`,
  );
  for (const finding of result.findings) {
    process.stderr.write(`policy finding: ${finding}\n`);
  }
  return result.findings.length === 0 ? 0 : 1;
}

if (require.main === module) {
  try {
    process.exitCode = run();
  } catch (error) {
    process.stderr.write(`supply-chain inventory failed: ${error.message}\n`);
    process.exitCode = 1;
  }
}

module.exports = {
  buildLicenseReport,
  buildSbom,
  displayManifestPath,
  duplicateVersionFindings,
  inspect,
  parseLockSources,
  run,
};
