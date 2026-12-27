import { createHash } from "node:crypto";
import console from "node:console";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync
} from "node:fs";
import { basename, dirname, extname, join, relative, resolve, sep } from "node:path";
import { spawnSync } from "node:child_process";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";
import parseSpdx from "spdx-expression-parse";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const POLICY_PATH = "docs/licenses/desktop-policy.json";
const SBOM_PATH = "docs/licenses/desktop.cdx.json";
const NOTICES_PATH = "docs/licenses/desktop-third-party-notices.md";
const ASSET_EXTENSIONS = new Set([
  ".gif",
  ".icns",
  ".ico",
  ".jpeg",
  ".jpg",
  ".otf",
  ".png",
  ".svg",
  ".ttf",
  ".webp",
  ".woff",
  ".woff2"
]);
const GENERATED_ASSET_ROOTS = [
  // A local Gradle build copies the app's own assets under `app/build/`, and
  // the Rust library `scripts/build-ios-host.sh` links lands in
  // `ios/Frameworks/`. Both are git-ignored outputs of registered inputs, and
  // counting them would report the same file twice on a developer machine that
  // has built an APK or an IPA.
  resolve(ROOT, "apps/mobile/android/app/build"),
  resolve(ROOT, "apps/mobile/ios/Frameworks")
];

function read(path) {
  return readFileSync(join(ROOT, path), "utf8");
}

function sha256(content) {
  return createHash("sha256").update(content).digest("hex");
}

const CARGO_METADATA_TIMEOUT_MS = 300_000;
let atomicWriteSeq = 0;

export function writeFileAtomic(targetPath, content) {
  const dir = dirname(targetPath);
  mkdirSync(dir, { recursive: true });
  const writeOptions =
    typeof content === "string"
      ? { encoding: "utf8", flag: "wx" }
      : { flag: "wx" };
  let tempPath = "";
  for (let attempt = 0; attempt < 64; attempt += 1) {
    const seq = atomicWriteSeq++;
    const candidate = join(
      dir,
      `.${basename(targetPath)}.tmp-${process.pid}-${Date.now()}-${seq}`
    );
    try {
      writeFileSync(candidate, content, writeOptions);
      tempPath = candidate;
      break;
    } catch (error) {
      if (error && typeof error === "object" && error.code === "EEXIST") {
        continue;
      }
      rmSync(candidate, { force: true });
      throw error;
    }
  }
  if (!tempPath) {
    throw new Error(`could not allocate unique temporary file for ${targetPath}`);
  }
  try {
    renameSync(tempPath, targetPath);
  } catch (error) {
    rmSync(tempPath, { force: true });
    throw error;
  }
}

function metadata() {
  const result = spawnSync(
    "cargo",
    ["metadata", "--locked", "--format-version", "1"],
    {
      cwd: ROOT,
      encoding: "utf8",
      maxBuffer: 128 * 1024 * 1024,
      timeout: CARGO_METADATA_TIMEOUT_MS,
      windowsHide: true
    }
  );
  if (result.error) {
    if (result.error.code === "ETIMEDOUT") {
      throw new Error(
        `cargo metadata timed out after ${CARGO_METADATA_TIMEOUT_MS}ms: ${result.error.message}`
      );
    }
    throw new Error(`cargo metadata failed to start: ${result.error.message}`);
  }
  if (result.status !== 0) {
    if (result.stderr) process.stderr.write(result.stderr);
    throw new Error(`cargo metadata exited with status ${result.status ?? 1}`);
  }
  return JSON.parse(result.stdout);
}

function posixPath(path) {
  return path.split(sep).join("/");
}

function repositoryPath(absolutePath, errors = null) {
  const resolvedPath = resolve(absolutePath);
  if (resolvedPath !== ROOT && !resolvedPath.startsWith(`${ROOT}${sep}`)) {
    const message = `path escapes the repository: ${absolutePath}`;
    if (errors) {
      errors.push(message);
      return null;
    }
    throw new Error(message);
  }
  return posixPath(relative(ROOT, resolvedPath)) || ".";
}

function packageSource(pkg) {
  if (pkg.source) return pkg.source;
  return `path:${repositoryPath(dirname(pkg.manifest_path))}`;
}

function packageRef(pkg) {
  const sourceHash = sha256(packageSource(pkg)).slice(0, 16);
  return `cargo:${pkg.name}@${pkg.version}:${sourceHash}`;
}

function compareText(left, right) {
  return left < right ? -1 : left > right ? 1 : 0;
}

function runtimeGraph(graph, rootPackageName) {
  const rootPackage = graph.packages.find((pkg) => pkg.name === rootPackageName);
  if (!rootPackage) {
    throw new Error(`Cargo package ${rootPackageName} was not found`);
  }

  const nodes = new Map(graph.resolve.nodes.map((node) => [node.id, node]));
  const reachable = new Set();
  const pending = [rootPackage.id];
  while (pending.length) {
    const id = pending.pop();
    if (reachable.has(id)) continue;
    reachable.add(id);
    const node = nodes.get(id);
    if (!node) {
      throw new Error(`Cargo resolve node is missing for ${id}`);
    }
    for (const dependency of node.deps) {
      if (
        dependency.dep_kinds.length === 0 ||
        dependency.dep_kinds.some((kind) => kind.kind !== "dev")
      ) {
        pending.push(dependency.pkg);
      }
    }
  }

  const packages = graph.packages
    .filter((pkg) => reachable.has(pkg.id))
    .sort((left, right) => {
      return (
        compareText(left.name, right.name) ||
        compareText(left.version, right.version) ||
        compareText(packageSource(left), packageSource(right))
      );
    });
  const packageById = new Map(packages.map((pkg) => [pkg.id, pkg]));
  const dependencies = packages.map((pkg) => {
    const node = nodes.get(pkg.id);
    const dependsOn = node.deps
      .filter((dependency) => {
        return (
          reachable.has(dependency.pkg) &&
          (dependency.dep_kinds.length === 0 ||
            dependency.dep_kinds.some((kind) => kind.kind !== "dev"))
        );
      })
      .map((dependency) => packageRef(packageById.get(dependency.pkg)))
      .filter((ref, index, refs) => refs.indexOf(ref) === index)
      .sort();
    return { ref: packageRef(pkg), dependsOn };
  });
  return { rootPackage, packages, dependencies };
}

function loadPolicy(errors) {
  let policy;
  try {
    policy = JSON.parse(read(POLICY_PATH));
  } catch (error) {
    errors.push(
      `Failed to parse ${POLICY_PATH}: ${error instanceof Error ? error.message : String(error)}`
    );
    return null;
  }

  let fatal = false;
  if (policy.schemaVersion !== "vibex-license-policy.v1") {
    errors.push(`${POLICY_PATH} has an unsupported schemaVersion`);
    fatal = true;
  }
  if (policy.graphScope !== "all-target-normal-and-build") {
    errors.push(`${POLICY_PATH} must audit all target-specific normal and build dependencies`);
  }
  for (const key of [
    "allowedLicenses",
    "allowedExceptions",
    "packageLicenseOverrides",
    "assetInputs",
    "fontInputs",
    "nativeInputs",
    "installerInputs",
    "systemRuntimePrerequisites"
  ]) {
    if (!Array.isArray(policy[key])) {
      errors.push(`${POLICY_PATH} is missing array ${key}`);
      fatal = true;
    }
  }
  if (fatal) return null;

  const allowedLicenses = new Set();
  for (const entry of policy.allowedLicenses) {
    if (!entry.id?.trim() || !entry.rationale?.trim()) {
      errors.push(`${POLICY_PATH} contains an allowed license without id or rationale`);
      continue;
    }
    if (allowedLicenses.has(entry.id)) {
      errors.push(`duplicate allowed license ${entry.id}`);
    } else {
      allowedLicenses.add(entry.id);
    }
  }
  return {
    policy,
    allowedLicenses,
    allowedExceptions: new Set(policy.allowedExceptions),
    unapprovedSelections: [],
    errors,
    graphOutputsComplete: true
  };
}

function normalizeExpression(expression, policy) {
  const trimmed = expression.trim();
  return policy.expressionNormalizations?.[trimmed] ?? trimmed;
}

function selectApprovedLicense(ast, allowedLicenses, allowedExceptions) {
  if (ast.license) {
    if (!allowedLicenses.has(ast.license)) return null;
    if (ast.exception && !allowedExceptions.has(ast.exception)) return null;
    return ast.exception ? `${ast.license} WITH ${ast.exception}` : ast.license;
  }
  const left = selectApprovedLicense(ast.left, allowedLicenses, allowedExceptions);
  const right = selectApprovedLicense(ast.right, allowedLicenses, allowedExceptions);
  if (ast.conjunction === "or") return left ?? right;
  if (ast.conjunction === "and" && left && right) return `(${left} AND ${right})`;
  return null;
}

function auditExpression(expression, context, policyState) {
  const normalized = normalizeExpression(expression, policyState.policy);
  let ast;
  try {
    ast = parseSpdx(normalized);
  } catch (error) {
    policyState.errors.push(
      `${context} has an invalid SPDX expression ${JSON.stringify(normalized)}: ${error.message}`
    );
    policyState.graphOutputsComplete = false;
    return { declared: normalized, selected: null, approved: false };
  }
  const selected = selectApprovedLicense(
    ast,
    policyState.allowedLicenses,
    policyState.allowedExceptions
  );
  if (!selected) {
    policyState.unapprovedSelections.push({ context, declared: normalized });
    return { declared: normalized, selected: null, approved: false };
  }
  return { declared: normalized, selected, approved: true };
}

function policySelection(license) {
  return license.selected ?? "UNAPPROVED";
}

function packageLicenses(packages, policyState) {
  const overrideUses = policyState.policy.packageLicenseOverrides.map((override) => ({
    override,
    used: false
  }));

  const audited = new Map();
  for (const pkg of packages) {
    let expression = pkg.license?.trim();
    let evidence = "cargo-manifest";
    const matchingOverrides = overrideUses.filter(({ override }) => {
      if (override.name !== pkg.name || override.version !== pkg.version) return false;
      if (override.source) return override.source === (pkg.source ?? "");
      if (override.sourcePath) {
        return resolve(pkg.manifest_path) === resolve(ROOT, override.sourcePath, "Cargo.toml");
      }
      if (override.sourceRepository) {
        return pkg.source?.startsWith(`git+${override.sourceRepository}#`) ?? false;
      }
      return false;
    });
    if (matchingOverrides.length > 1) {
      policyState.errors.push(`multiple license overrides match ${pkg.name} ${pkg.version}`);
      policyState.graphOutputsComplete = false;
    }
    const overrideUse = matchingOverrides[0];
    if (expression && overrideUse) {
      policyState.errors.push(
        `stale license override for ${pkg.name} ${pkg.version}; its manifest now declares ${expression}`
      );
      for (const match of matchingOverrides) match.used = true;
    }
    if (!expression) {
      if (!overrideUse) {
        policyState.errors.push(`missing license metadata for ${pkg.name} ${pkg.version}`);
        policyState.graphOutputsComplete = false;
        audited.set(pkg.id, {
          declared: "MISSING",
          selected: null,
          approved: false,
          evidence: "missing"
        });
        continue;
      }
      overrideUse.used = true;
      const packageRoot = dirname(pkg.manifest_path);
      const evidencePath = resolve(packageRoot, overrideUse.override.evidencePath);
      if (evidencePath !== packageRoot && !evidencePath.startsWith(`${packageRoot}${sep}`)) {
        policyState.errors.push(
          `license evidence escapes package root for ${pkg.name} ${pkg.version}`
        );
        policyState.graphOutputsComplete = false;
      } else if (!existsSync(evidencePath)) {
        policyState.errors.push(`missing license evidence for ${pkg.name}: ${evidencePath}`);
        policyState.graphOutputsComplete = false;
      } else {
        const evidenceHash = sha256(readFileSync(evidencePath));
        if (evidenceHash !== overrideUse.override.evidenceSha256) {
          policyState.errors.push(`license evidence hash changed for ${pkg.name} ${pkg.version}`);
          policyState.graphOutputsComplete = false;
        }
        evidence = `${overrideUse.override.upstreamPath}#sha256=${evidenceHash}`;
      }
      expression = overrideUse.override.licenseExpression;
    }
    audited.set(pkg.id, {
      ...auditExpression(expression, `${pkg.name} ${pkg.version}`, policyState),
      evidence
    });
  }
  for (const { override, used } of overrideUses) {
    if (!used) {
      policyState.errors.push(
        `unused package license override for ${override.name} ${override.version}`
      );
    }
  }
  return audited;
}

function walkFiles(root, errors) {
  const files = [];
  function walk(directory) {
    for (const entry of readdirSync(directory).sort()) {
      const absolute = join(directory, entry);
      const stat = lstatSync(absolute);
      if (stat.isSymbolicLink()) {
        errors.push(`provenance input must not be a symlink: ${absolute}`);
        continue;
      }
      if (stat.isDirectory()) walk(absolute);
      else if (stat.isFile()) files.push(absolute);
    }
  }
  walk(root);
  return files;
}

function treeDigest(root, files) {
  const hash = createHash("sha256");
  for (const file of files) {
    hash.update(posixPath(relative(root, file)));
    hash.update("\0");
    hash.update(readFileSync(file));
    hash.update("\0");
  }
  return hash.digest("hex");
}

function auditInputs(policyState, runtime) {
  const fileInputs = [];
  const distributedInputs = [];
  const registeredFiles = new Set();
  const inputIds = new Set();

  for (const collectionName of ["assetInputs", "fontInputs"]) {
    for (const input of policyState.policy[collectionName]) {
      if (
        !input.id?.trim() ||
        !input.name?.trim() ||
        !input.version?.trim() ||
        (!input.root?.trim() && !input.packageRelativeRoot?.trim())
      ) {
        policyState.errors.push(
          `${collectionName} entry is missing id, name, version, or input root`
        );
        policyState.graphOutputsComplete = false;
        continue;
      }
      if (inputIds.has(input.id)) {
        policyState.errors.push(`duplicate provenance input id ${input.id}`);
        policyState.graphOutputsComplete = false;
        continue;
      }
      inputIds.add(input.id);

      let root;
      if (input.root) {
        root = resolve(ROOT, input.root);
        if (repositoryPath(root, policyState.errors) === null) {
          policyState.graphOutputsComplete = false;
          continue;
        }
      } else {
        const owner = runtime.packages.find((pkg) => pkg.name === input.ownerPackage);
        if (!owner) {
          policyState.errors.push(`asset owner package was not found: ${input.ownerPackage}`);
          policyState.graphOutputsComplete = false;
          continue;
        }
        const packageRoot = dirname(owner.manifest_path);
        root = resolve(packageRoot, input.packageRelativeRoot);
        if (root !== packageRoot && !root.startsWith(`${packageRoot}${sep}`)) {
          policyState.errors.push(
            `${input.id} packageRelativeRoot escapes ${input.ownerPackage}`
          );
          policyState.graphOutputsComplete = false;
          continue;
        }
      }

      if (!existsSync(root) || !lstatSync(root).isDirectory()) {
        policyState.errors.push(
          `${collectionName} root does not exist: ${input.root ?? input.packageRelativeRoot}`
        );
        policyState.graphOutputsComplete = false;
        continue;
      }

      let files = [];
      let filesOk = true;
      if (input.files !== undefined) {
        if (
          !Array.isArray(input.files) ||
          input.files.length === 0 ||
          JSON.stringify(input.files) !== JSON.stringify([...new Set(input.files)].sort())
        ) {
          policyState.errors.push(
            `${input.id} files must be a non-empty unique list in stable order`
          );
          policyState.graphOutputsComplete = false;
          filesOk = false;
        } else {
          for (const path of input.files) {
            const file = resolve(root, path);
            if (file === root || !file.startsWith(`${root}${sep}`)) {
              policyState.errors.push(`${input.id} file escapes its provenance root: ${path}`);
              policyState.graphOutputsComplete = false;
              filesOk = false;
              continue;
            }
            if (
              !existsSync(file) ||
              !lstatSync(file).isFile() ||
              lstatSync(file).isSymbolicLink()
            ) {
              policyState.errors.push(
                `${input.id} file is missing, not regular, or a symlink: ${path}`
              );
              policyState.graphOutputsComplete = false;
              filesOk = false;
              continue;
            }
            files.push(file);
          }
        }
      } else {
        files = walkFiles(root, policyState.errors);
      }

      for (const file of files) registeredFiles.add(resolve(file));

      if (filesOk) {
        const allowedExtensions = new Set(input.extensions);
        const unexpected = files.filter(
          (file) => !allowedExtensions.has(extname(file).toLowerCase())
        );
        if (unexpected.length) {
          policyState.errors.push(
            `${input.id} contains unreviewed file types: ${unexpected.map((file) => repositoryPath(file)).join(", ")}`
          );
        }
        const digest = treeDigest(root, files);
        if (files.length !== input.expectedFileCount || digest !== input.treeSha256) {
          policyState.errors.push(
            `${input.id} provenance changed: expected ${input.expectedFileCount}/${input.treeSha256}, ` +
              `found ${files.length}/${digest}`
          );
        }
      }

      fileInputs.push({
        input,
        kind: collectionName === "fontInputs" ? "font" : "asset",
        files: input.root
          ? files.map((file) => repositoryPath(file))
          : files.map((file) => posixPath(relative(root, file))),
        licenses: auditExpression(input.licenseExpression, input.id, policyState)
      });
    }
  }

  for (const collectionName of ["nativeInputs", "installerInputs"]) {
    for (const input of policyState.policy[collectionName]) {
      if (
        !input.id?.trim() ||
        !input.name?.trim() ||
        !input.version?.trim() ||
        !input.source?.trim() ||
        !input.licenseExpression?.trim() ||
        !input.distribution?.trim() ||
        !Array.isArray(input.platforms) ||
        input.platforms.length === 0 ||
        !/^[a-f0-9]{64}$/.test(input.sha256 ?? "")
      ) {
        policyState.errors.push(
          `${collectionName} entry (${input.id ?? "unknown"}) is missing versioned source, SHA-256, license, platform, or distribution metadata`
        );
        policyState.graphOutputsComplete = false;
        continue;
      }
      if (inputIds.has(input.id)) {
        policyState.errors.push(`duplicate provenance input id ${input.id}`);
        policyState.graphOutputsComplete = false;
        continue;
      }
      inputIds.add(input.id);
      distributedInputs.push({
        input,
        kind: collectionName === "installerInputs" ? "installer" : "native",
        licenses: auditExpression(input.licenseExpression, input.id, policyState)
      });
    }
  }

  for (const input of policyState.policy.systemRuntimePrerequisites) {
    if (!input.id?.trim() || !input.name?.trim() || !input.licenseExpression?.trim()) {
      policyState.errors.push(
        "systemRuntimePrerequisites entry is missing id, name, or licenseExpression"
      );
      continue;
    }
    if (inputIds.has(input.id)) {
      policyState.errors.push(`duplicate provenance input id ${input.id}`);
      continue;
    }
    inputIds.add(input.id);
    auditExpression(input.licenseExpression, input.id, policyState);
  }

  // Every app that ships artwork. The GPUI mobile client that used to carry its
  // own copies is gone; the nsh client keeps its app icon in `ios/Resources`.
  const scanRoots = [resolve(ROOT, "apps/desktop"), resolve(ROOT, "apps/mobile")];
  const unregistered = scanRoots
    .filter(existsSync)
    .flatMap((dir) => walkFiles(dir, policyState.errors))
    .filter(
      (file) =>
        !GENERATED_ASSET_ROOTS.some(
          (generatedRoot) => file === generatedRoot || file.startsWith(`${generatedRoot}${sep}`)
        )
    )
    .filter((file) => ASSET_EXTENSIONS.has(extname(file).toLowerCase()))
    .filter((file) => !registeredFiles.has(resolve(file)));
  if (unregistered.length) {
    policyState.errors.push(
      `unregistered GPUI assets/fonts: ${unregistered.map((file) => repositoryPath(file)).join(", ")}`
    );
  }
  return { fileInputs, distributedInputs };
}

function externalReferences(pkg) {
  const references = [];
  if (pkg.repository?.startsWith("http")) {
    references.push({ type: "vcs", url: pkg.repository });
  } else if (pkg.source?.startsWith("git+")) {
    references.push({ type: "vcs", url: pkg.source.slice(4) });
  } else if (pkg.source?.startsWith("registry+")) {
    references.push({
      type: "distribution",
      url: `https://crates.io/crates/${encodeURIComponent(pkg.name)}/${encodeURIComponent(pkg.version)}`
    });
  }
  return references;
}

function packageComponent(pkg, license) {
  const component = {
    type: pkg.name === "vibex-desktop" ? "application" : "library",
    "bom-ref": packageRef(pkg),
    name: pkg.name,
    version: pkg.version,
    licenses: [{ expression: license.declared }],
    purl: `pkg:cargo/${encodeURIComponent(pkg.name)}@${encodeURIComponent(pkg.version)}`,
    properties: [
      { name: "vibex:cargo-source", value: packageSource(pkg) },
      { name: "vibex:selected-license", value: policySelection(license) },
      { name: "vibex:license-policy-status", value: license.approved ? "approved" : "unapproved" },
      { name: "vibex:license-evidence", value: license.evidence }
    ]
  };
  const references = externalReferences(pkg);
  if (references.length) component.externalReferences = references;
  return component;
}

function inputComponent(auditedInput) {
  const { input, kind, licenses } = auditedInput;
  return {
    type: "file",
    "bom-ref": `${kind}:${input.id}:${input.treeSha256.slice(0, 16)}`,
    name: input.name,
    version: input.version,
    licenses: [{ expression: licenses.declared }],
    hashes: [{ alg: "SHA-256", content: input.treeSha256 }],
    externalReferences: [{ type: "vcs", url: input.source }],
    properties: [
      { name: "vibex:input-kind", value: kind },
      {
        name: "vibex:asset-root",
        value: input.root ?? `${input.ownerPackage}:${input.packageRelativeRoot}`
      },
      { name: "vibex:file-count", value: String(input.expectedFileCount) },
      { name: "vibex:selected-license", value: policySelection(licenses) }
    ]
  };
}

function distributedInputComponent(auditedInput) {
  const { input, kind, licenses } = auditedInput;
  const properties = [
    { name: "vibex:input-kind", value: kind },
    { name: "vibex:platforms", value: input.platforms.join(",") },
    { name: "vibex:selected-license", value: policySelection(licenses) },
    { name: "vibex:distribution-role", value: input.distribution }
  ];
  if (input.licenseEvidence) {
    properties.push({ name: "vibex:license-evidence", value: input.licenseEvidence });
  }
  return {
    type: "application",
    "bom-ref": `${kind}:${input.id}:${input.sha256.slice(0, 16)}`,
    name: input.name,
    version: input.version,
    licenses: [{ expression: licenses.declared }],
    hashes: [{ alg: "SHA-256", content: input.sha256 }],
    externalReferences: [{ type: "distribution", url: input.source }],
    properties
  };
}

function generateSbom(runtime, licenses, auditedFileInputs, auditedDistributedInputs, policyState) {
  const rootComponent = packageComponent(runtime.rootPackage, licenses.get(runtime.rootPackage.id));
  const inputComponents = auditedFileInputs.map(inputComponent);
  const distributedComponents = auditedDistributedInputs.map(distributedInputComponent);
  const dependencies = runtime.dependencies.map((dependency) => ({
    ref: dependency.ref,
    dependsOn: [...dependency.dependsOn]
  }));
  for (const auditedInput of auditedFileInputs) {
    const owner = runtime.packages.find((pkg) => pkg.name === auditedInput.input.ownerPackage);
    if (!owner) {
      policyState.errors.push(`asset owner package was not found: ${auditedInput.input.ownerPackage}`);
      continue;
    }
    const ownerDependency = dependencies.find((dependency) => dependency.ref === packageRef(owner));
    ownerDependency.dependsOn.push(
      `${auditedInput.kind}:${auditedInput.input.id}:${auditedInput.input.treeSha256.slice(0, 16)}`
    );
    ownerDependency.dependsOn.sort();
  }
  for (const component of inputComponents) {
    dependencies.push({ ref: component["bom-ref"], dependsOn: [] });
  }
  const rootDependency = dependencies.find(
    (dependency) => dependency.ref === packageRef(runtime.rootPackage)
  );
  if (!rootDependency) {
    policyState.errors.push("SBOM root dependency entry is missing");
  } else {
    for (const component of distributedComponents) {
      rootDependency.dependsOn.push(component["bom-ref"]);
      dependencies.push({ ref: component["bom-ref"], dependsOn: [] });
    }
    rootDependency.dependsOn.sort();
  }
  dependencies.sort((left, right) => compareText(left.ref, right.ref));

  return {
    bomFormat: "CycloneDX",
    specVersion: "1.6",
    version: 1,
    metadata: {
      component: rootComponent,
      properties: [
        { name: "vibex:graph-scope", value: policyState.policy.graphScope },
        { name: "vibex:license-policy", value: POLICY_PATH }
      ]
    },
    components: [
      ...runtime.packages
        .filter((pkg) => pkg.id !== runtime.rootPackage.id)
        .map((pkg) => packageComponent(pkg, licenses.get(pkg.id))),
      ...inputComponents,
      ...distributedComponents
    ],
    dependencies
  };
}

function escapeCell(value) {
  return String(value).replaceAll("|", "\\|").replaceAll("\n", " ");
}

function generateNotices(runtime, licenses, auditedInputs, policy, unapprovedSelections) {
  const copyleftSelections = [
    ...new Set(
      [...licenses.values()]
        .map((license) => license.selected)
        .filter((selected) => selected && /\b(?:A?GPL|LGPL)-/i.test(selected))
    )
  ].sort();
  const policySummary = unapprovedSelections.length
    ? `${unapprovedSelections.length} unapproved selection(s) are marked UNAPPROVED; this graph is not distribution-approved.`
    : copyleftSelections.length
      ? `Intentional copyleft selections: ${copyleftSelections.join(", ")}. Alternative license expressions use the policy selection shown below.`
      : "License expressions with alternatives use the policy selection shown below.";
  const lines = [
    "# Desktop GPUI Third-Party Notices",
    "",
    "Generated by `node scripts/check-licenses.mjs --write`. Manual edits are rejected.",
    "",
    `Scope: ${policy.graphScope}; Cargo dev dependencies are excluded and target-specific normal/build dependencies for all platforms are included.`,
    "",
    `Rust components: ${runtime.packages.length - 1} third-party packages plus the Vibex application root.`,
    `Registered asset/font bundles: ${auditedInputs.length}.`,
    policySummary,
    "",
    "This inventory records source and license provenance. The corresponding license texts remain in each Cargo source package or registered distribution input.",
    "",
    "## Rust Dependencies",
    "",
    "| Package | Version | Source | Declared license | Policy selection | Evidence |",
    "| --- | --- | --- | --- | --- | --- |"
  ];
  for (const pkg of runtime.packages.filter((pkg) => pkg.id !== runtime.rootPackage.id)) {
    const license = licenses.get(pkg.id);
    lines.push(
      `| ${escapeCell(pkg.name)} | ${escapeCell(pkg.version)} | ${escapeCell(packageSource(pkg))} | ` +
        `${escapeCell(license.declared)} | ${escapeCell(policySelection(license))} | ${escapeCell(license.evidence)} |`
    );
  }
  lines.push("", "## Assets And Fonts", "");
  if (!auditedInputs.length) {
    lines.push("No bundled asset or font inputs are registered.");
  } else {
    lines.push(
      "| Input | Files | Source | Declared license | Policy selection |",
      "| --- | ---: | --- | --- | --- |"
    );
    for (const { input, licenses: inputLicenses } of auditedInputs) {
      lines.push(
        `| ${escapeCell(input.name)} | ${input.expectedFileCount} | ${escapeCell(input.source)} | ` +
          `${escapeCell(inputLicenses.declared)} | ${escapeCell(policySelection(inputLicenses))} |`
      );
    }
  }
  lines.push(
    "",
    "## Native And Installer Inputs",
    "",
    `Redistributed native inputs: ${policy.nativeInputs.length}.`,
    `Redistributed installer inputs: ${policy.installerInputs.length}.`,
    `System-provided runtime prerequisites (not redistributed): ${policy.systemRuntimePrerequisites.length}.`,
    ""
  );
  const nativeAndInstallerInputs = [
    ...policy.nativeInputs.map((input) => ({ kind: "native", input })),
    ...policy.installerInputs.map((input) => ({ kind: "installer", input }))
  ];
  if (nativeAndInstallerInputs.length) {
    lines.push(
      "| Kind | Input | Version | Platforms | Source | Declared license | Distribution |",
      "| --- | --- | --- | --- | --- | --- | --- |"
    );
    for (const { kind, input } of nativeAndInstallerInputs) {
      lines.push(
        `| ${kind} | ${escapeCell(input.name)} | ${escapeCell(input.version ?? "unversioned")} | ` +
          `${escapeCell((input.platforms ?? []).join(", ") || "all")} | ` +
          `${escapeCell(input.source ?? "repository policy")} | ${escapeCell(input.licenseExpression)} | ` +
          `${escapeCell(input.distribution ?? "redistributed")} |`
      );
    }
    lines.push("");
  }
  return `${lines.join("\n").trimEnd()}\n`;
}

function verifyOrWrite(path, content, write, errors) {
  const absolute = join(ROOT, path);
  if (write) {
    writeFileAtomic(absolute, content);
    return;
  }
  if (!existsSync(absolute)) {
    errors.push(`${path} is missing; run the generator with --write`);
    return;
  }
  if (readFileSync(absolute, "utf8") !== content) {
    errors.push(
      `${path} is stale; review the graph and run node scripts/check-licenses.mjs --write`
    );
  }
}

export function runLicenseChecks({ write = false } = {}) {
  const errors = [];
  const policyState = loadPolicy(errors);
  if (!policyState) {
    for (const error of errors) console.error(error);
    return {
      ok: false,
      summary: `${errors.length} license policy schema error(s)`,
      errors
    };
  }

  let graph;
  let runtime;
  try {
    graph = metadata();
    runtime = runtimeGraph(graph, policyState.policy.rootPackage);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    errors.push(message);
    for (const item of errors) console.error(item);
    return {
      ok: false,
      summary: message,
      errors
    };
  }

  const licenses = packageLicenses(runtime.packages, policyState);
  const auditedInputs = auditInputs(policyState, runtime);

  if (policyState.graphOutputsComplete) {
    const sbom = `${JSON.stringify(
      generateSbom(
        runtime,
        licenses,
        auditedInputs.fileInputs,
        auditedInputs.distributedInputs,
        policyState
      ),
      null,
      2
    )}\n`;
    const notices = generateNotices(
      runtime,
      licenses,
      auditedInputs.fileInputs,
      policyState.policy,
      policyState.unapprovedSelections
    );
    if (!write || policyState.errors.length === 0) {
      verifyOrWrite(SBOM_PATH, sbom, write, policyState.errors);
      verifyOrWrite(NOTICES_PATH, notices, write, policyState.errors);
    }
  }

  if (policyState.unapprovedSelections.length) {
    const detail = policyState.unapprovedSelections
      .map((selection) => `${selection.context}: ${selection.declared}`)
      .join(", ");
    policyState.errors.push(
      `GPUI license inventory contains ${policyState.unapprovedSelections.length} unapproved selection(s): ${detail}`
    );
  }

  if (policyState.errors.length > 0) {
    for (const error of policyState.errors) console.error(error);
    return {
      ok: false,
      summary: `${policyState.errors.length} license/provenance check error(s)`,
      errors: policyState.errors
    };
  }

  const summary =
    `GPUI license graph verified: ${runtime.packages.length} Cargo packages, ` +
    `${auditedInputs.fileInputs.length} asset/font bundles, ` +
    `${auditedInputs.distributedInputs.length} native/installer inputs, all license selections approved`;
  console.log(summary);
  return {
    ok: true,
    summary,
    errors: []
  };
}

function isMainModule() {
  return Boolean(process.argv[1]) && pathToFileURL(resolve(process.argv[1])).href === import.meta.url;
}

if (isMainModule()) {
  const args = process.argv.slice(2);
  if (args.some((arg) => arg !== "--write") || args.filter((arg) => arg === "--write").length > 1) {
    console.error("usage: node scripts/check-licenses.mjs [--write]");
    process.exit(1);
  }
  const write = args.includes("--write");
  const result = runLicenseChecks({ write });
  if (!result.ok) process.exitCode = 1;
}
