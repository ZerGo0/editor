//! The `<Name>.xcodeproj` that wraps what Coffee built, so Xcode can do the two things only it can:
//! provision a physical iPhone automatically, and archive for the App Store.
//!
//! Nothing here is source. The project has one stub `main` (so the target links an app at all), a Run
//! Script phase that copies the bundle Coffee assembled — the real Rust binary, `Assets.car`,
//! resources and frameworks — into Xcode's own bundle, and the signing settings automatic signing
//! needs: a team, a bundle id and the app's entitlements, if it has any. Everything else is the
//! smallest project `xcodebuild` accepts.
//!
//! The project is deterministic: the same app writes the same file, so a regenerated one diffs clean
//! and a build that failed can be inspected with `xcodebuild -list`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What the project wraps.
pub struct Spec {
    /// The app's name: the target, the scheme and the `.app`.
    pub name: String,
    pub bundle_id: String,
    /// The Apple Developer team Xcode provisions for; with none, the project is a simulator one.
    pub team: Option<String>,
    pub min_ios: String,
    /// The assembled `<Name>.app`: what the Run Script copies into Xcode's bundle.
    pub bundle: PathBuf,
    /// `UIDeviceFamily`: 1 iPhone, 2 iPad.
    pub family: Vec<u8>,
    /// The app's entitlements plist, copied in as `<Name>.entitlements` for Xcode to sign with, so the
    /// profile it makes grants them.
    pub entitlements: Option<PathBuf>,
}

/// Writes `<dir>/<Name>.xcodeproj` and its shared scheme beside a `stub.c` and a copy of the app's
/// `Info.plist`, and returns the project's path. Runs nothing: Xcode opens only if the caller asks.
pub fn write(dir: &Path, spec: &Spec) -> Result<PathBuf, String> {
    let project = dir.join(format!("{}.xcodeproj", spec.name));
    let scheme_dir = project.join("xcshareddata/xcschemes");
    std::fs::create_dir_all(&scheme_dir).map_err(|e| format!("{}: {e}", scheme_dir.display()))?;
    let plist = spec.bundle.join("Info.plist");
    let text = std::fs::read_to_string(&plist).map_err(|e| format!("{}: {e}", plist.display()))?;
    std::fs::write(dir.join("Info.plist"), text).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(dir.join("stub.c"), "int main(void) { return 0; }\n").map_err(|e| format!("{}: {e}", dir.display()))?;
    if let Some(entitlements) = &spec.entitlements {
        crate::bundle::copy(entitlements, &dir.join(format!("{}.entitlements", spec.name)))?;
    }
    std::fs::write(project.join("project.pbxproj"), pbxproj(spec)).map_err(|e| format!("{}: {e}", project.display()))?;
    std::fs::write(scheme_dir.join(format!("{}.xcscheme", spec.name)), scheme(spec)).map_err(|e| format!("{}: {e}", scheme_dir.display()))?;
    Ok(project)
}

/// Where Xcode puts the app it built: `<derived>/Build/Products/<Configuration>-iphoneos/<Name>.app`.
pub fn product(derived: &Path, configuration: &str, name: &str) -> PathBuf {
    derived.join("Build/Products").join(format!("{configuration}-iphoneos")).join(format!("{name}.app"))
}

/// Builds the project `write` made, letting Xcode make the profile, register the device and sign, and
/// returns the app it produced. `ASC_KEY_PATH`, `ASC_KEY_ID` and `ASC_ISSUER_ID` sign in with an App
/// Store Connect key instead of the Apple ID Xcode's Accounts hold.
pub fn build(project: &Path, name: &str, configuration: &str, destination: &str, derived: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(derived).map_err(|e| format!("{}: {e}", derived.display()))?;
    let mut cmd = Command::new("xcrun");
    cmd.args(["xcodebuild", "-project"])
        .arg(project)
        .args(["-scheme", name, "-configuration", configuration, "-destination", destination, "-derivedDataPath"])
        .arg(derived)
        .arg("-allowProvisioningUpdates");
    if registers_devices() {
        cmd.arg("-allowProvisioningDeviceRegistration");
    }
    if let (Some(path), Some(id), Some(issuer)) = (env("ASC_KEY_PATH"), env("ASC_KEY_ID"), env("ASC_ISSUER_ID")) {
        cmd.args(["-authenticationKeyPath", &path, "-authenticationKeyID", &id, "-authenticationKeyIssuerID", &issuer]);
    }
    cmd.arg("build");
    let out = cmd.output().map_err(|e| format!("can't run xcrun xcodebuild: {e}"))?;
    let app = product(derived, configuration, name);
    if !out.status.success() || !app.is_dir() {
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let tail: Vec<&str> = said.lines().rev().take(25).collect::<Vec<_>>().into_iter().rev().collect();
        let missing = if out.status.success() { format!("xcodebuild succeeded but {} isn't there; ", app.display()) } else { String::new() };
        return Err(format!("{missing}{}", tail.join("\n")));
    }
    Ok(app)
}

/// Whether this Mac's `xcodebuild` knows `-allowProvisioningDeviceRegistration`, the flag that
/// registers a destination device's UDID on the developer portal: what an iPhone this Mac has never
/// been plugged into needs before a development profile can cover it.
fn registers_devices() -> bool {
    Command::new("xcrun").args(["xcodebuild", "-help"]).output().is_ok_and(|out| {
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        text.contains("-allowProvisioningDeviceRegistration")
    })
}

/// A non-empty environment variable.
fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
}

/// The project file: one app target, the stub's `Sources` phase, and the Run Script phase that puts
/// Coffee's own bundle in place, in the order Xcode runs them.
fn pbxproj(spec: &Spec) -> String {
    let (product, stub, plist, build_file) = (id("product"), id("stub.c"), id("Info.plist"), id("stub.c in Sources"));
    let (sources, frameworks, resources, script) = (id("Sources"), id("Frameworks"), id("Resources"), id("Run Script"));
    let (target, project, main_group, app_group, products) = (id("Target"), id("Project"), id("mainGroup"), id("AppGroup"), id("Products"));
    let (target_configs, project_configs) = (id("TargetConfigurations"), id("ProjectConfigurations"));
    let (project_debug, project_release) = (id("ProjectDebug"), id("ProjectRelease"));
    let (target_debug, target_release) = (id("TargetDebug"), id("TargetRelease"));
    let raw = &spec.name;
    let name = quote(&spec.name);
    let product_path = quote(&format!("{}.app", spec.name));
    let families = spec.family.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    let script_text = run_script(spec);
    let project_settings = settings(&[
        ("ALWAYS_SEARCH_USER_PATHS", "NO".into()),
        ("CLANG_ENABLE_MODULES", "YES".into()),
        ("CLANG_ENABLE_OBJC_ARC", "YES".into()),
        ("ENABLE_USER_SCRIPT_SANDBOXING", "NO".into()),
        ("IPHONEOS_DEPLOYMENT_TARGET", spec.min_ios.clone()),
        ("SDKROOT", "iphoneos".into()),
    ]);
    let project_debug_settings = project_settings.clone()
        + &settings(&[
            ("GCC_OPTIMIZATION_LEVEL", "0".into()),
            ("GCC_PREPROCESSOR_DEFINITIONS", "(\n\t\t\t\t\t\"DEBUG=1\",\n\t\t\t\t\t\"$(inherited)\",\n\t\t\t\t)".into()),
            ("MTL_ENABLE_DEBUG_INFO", "INCLUDE_SOURCE".into()),
            ("ONLY_ACTIVE_ARCH", "YES".into()),
        ]);
    let project_release_settings = project_settings
        + &settings(&[
            ("ENABLE_NS_ASSERTIONS", "NO".into()),
            ("MTL_ENABLE_DEBUG_INFO", "NO".into()),
            ("VALIDATE_PRODUCT", "YES".into()),
        ]);
    let target_settings = |debug: bool| {
        let mut pairs: Vec<(&str, String)> = vec![
            ("CODE_SIGN_STYLE", "Automatic".into()),
            ("COPY_PHASE_STRIP", "NO".into()),
            ("DEBUG_INFORMATION_FORMAT", if debug { "dwarf".into() } else { "\"dwarf-with-dsym\"".into() }),
        ];
        if spec.entitlements.is_some() {
            pairs.insert(0, ("CODE_SIGN_ENTITLEMENTS", quote(&format!("{}.entitlements", spec.name))));
        }
        if let Some(team) = &spec.team {
            pairs.push(("DEVELOPMENT_TEAM", team.clone()));
        }
        pairs.extend([
            ("GENERATE_INFOPLIST_FILE", "NO".into()),
            ("INFOPLIST_FILE", "Info.plist".into()),
            ("IPHONEOS_DEPLOYMENT_TARGET", spec.min_ios.clone()),
            ("PRODUCT_BUNDLE_IDENTIFIER", spec.bundle_id.clone()),
            ("PRODUCT_NAME", "\"$(TARGET_NAME)\"".into()),
            ("STRIP_INSTALLED_PRODUCT", "NO".into()),
            ("SUPPORTED_PLATFORMS", "\"iphoneos iphonesimulator\"".into()),
            ("SUPPORTS_MACCATALYST", "NO".into()),
            ("TARGETED_DEVICE_FAMILY", format!("\"{families}\"")),
        ]);
        if debug {
            pairs.push(("ONLY_ACTIVE_ARCH", "YES".into()));
        }
        settings(&pairs)
    };
    let (target_debug_settings, target_release_settings) = (target_settings(true), target_settings(false));
    format!(
        r#"// !$*UTF8*$!
{{
	archiveVersion = 1;
	classes = {{
	}};
	objectVersion = 56;
	objects = {{

/* Begin PBXBuildFile section */
		{build_file} /* stub.c in Sources */ = {{isa = PBXBuildFile; fileRef = {stub} /* stub.c */; }};
/* End PBXBuildFile section */

/* Begin PBXFileReference section */
		{plist} /* Info.plist */ = {{isa = PBXFileReference; lastKnownFileType = text.plist.xml; path = Info.plist; sourceTree = "<group>"; }};
		{product} /* {raw}.app */ = {{isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = {product_path}; sourceTree = BUILT_PRODUCTS_DIR; }};
		{stub} /* stub.c */ = {{isa = PBXFileReference; lastKnownFileType = sourcecode.c.c; path = stub.c; sourceTree = "<group>"; }};
/* End PBXFileReference section */

/* Begin PBXFrameworksBuildPhase section */
		{frameworks} /* Frameworks */ = {{
			isa = PBXFrameworksBuildPhase;
			buildActionMask = 2147483647;
			files = (
			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXFrameworksBuildPhase section */

/* Begin PBXGroup section */
		{main_group} = {{
			isa = PBXGroup;
			children = (
				{app_group} /* {raw} */,
				{products} /* Products */,
			);
			sourceTree = "<group>";
		}};
		{app_group} /* {raw} */ = {{
			isa = PBXGroup;
			children = (
				{plist} /* Info.plist */,
				{stub} /* stub.c */,
			);
			name = {name};
			sourceTree = "<group>";
		}};
		{products} /* Products */ = {{
			isa = PBXGroup;
			children = (
				{product} /* {raw}.app */,
			);
			name = Products;
			sourceTree = "<group>";
		}};
/* End PBXGroup section */

/* Begin PBXNativeTarget section */
		{target} /* {raw} */ = {{
			isa = PBXNativeTarget;
			buildConfigurationList = {target_configs} /* Build configuration list for PBXNativeTarget "{raw}" */;
			buildPhases = (
				{sources} /* Sources */,
				{frameworks} /* Frameworks */,
				{resources} /* Resources */,
				{script} /* Coffee bundle */,
			);
			buildRules = (
			);
			dependencies = (
			);
			name = {name};
			productName = {name};
			productReference = {product} /* {raw}.app */;
			productType = "com.apple.product-type.application";
		}};
/* End PBXNativeTarget section */

/* Begin PBXProject section */
		{project} /* Project object */ = {{
			isa = PBXProject;
			attributes = {{
				BuildIndependentTargetsInParallel = 1;
				LastUpgradeCheck = 1600;
				TargetAttributes = {{
					{target} = {{
						CreatedOnToolsVersion = 16.0;
					}};
				}};
			}};
			buildConfigurationList = {project_configs} /* Build configuration list for PBXProject "{raw}" */;
			compatibilityVersion = "Xcode 9.3";
			developmentRegion = en;
			hasScannedForEncodings = 0;
			knownRegions = (
				en,
				Base,
			);
			mainGroup = {main_group};
			productRefGroup = {products} /* Products */;
			projectDirPath = "";
			projectRoot = "";
			targets = (
				{target} /* {raw} */,
			);
		}};
/* End PBXProject section */

/* Begin PBXResourcesBuildPhase section */
		{resources} /* Resources */ = {{
			isa = PBXResourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXResourcesBuildPhase section */

/* Begin PBXShellScriptBuildPhase section */
		{script} /* Coffee bundle */ = {{
			isa = PBXShellScriptBuildPhase;
			alwaysOutOfDate = 1;
			buildActionMask = 2147483647;
			files = (
			);
			inputPaths = (
			);
			name = "Coffee bundle";
			outputPaths = (
			);
			runOnlyForDeploymentPostprocessing = 0;
			shellPath = /bin/sh;
			shellScript = {script_text};
		}};
/* End PBXShellScriptBuildPhase section */

/* Begin PBXSourcesBuildPhase section */
		{sources} /* Sources */ = {{
			isa = PBXSourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
				{build_file} /* stub.c in Sources */,
			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXSourcesBuildPhase section */

/* Begin XCBuildConfiguration section */
		{project_debug} /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
{project_debug_settings}			}};
			name = Debug;
		}};
		{project_release} /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
{project_release_settings}			}};
			name = Release;
		}};
		{target_debug} /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
{target_debug_settings}			}};
			name = Debug;
		}};
		{target_release} /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
{target_release_settings}			}};
			name = Release;
		}};
/* End XCBuildConfiguration section */

/* Begin XCConfigurationList section */
		{project_configs} /* Build configuration list for PBXProject "{raw}" */ = {{
			isa = XCConfigurationList;
			buildConfigurations = (
				{project_debug} /* Debug */,
				{project_release} /* Release */,
			);
			defaultConfigurationIsVisible = 0;
			defaultConfigurationName = Release;
		}};
		{target_configs} /* Build configuration list for PBXNativeTarget "{raw}" */ = {{
			isa = XCConfigurationList;
			buildConfigurations = (
				{target_debug} /* Debug */,
				{target_release} /* Release */,
			);
			defaultConfigurationIsVisible = 0;
			defaultConfigurationName = Release;
		}};
/* End XCConfigurationList section */
	}};
	rootObject = {project} /* Project object */;
}}
"#
    )
}

/// Build settings, one `KEY = VALUE;` a line, at the indentation a project file indents them to.
fn settings(pairs: &[(&str, String)]) -> String {
    pairs.iter().map(|(key, value)| format!("\t\t\t\t{key} = {value};\n")).collect()
}

/// The Run Script phase: what Coffee built goes into Xcode's bundle, except the `Info.plist`, which
/// Xcode processed from its copy of it — with the SDK's own keys filled in — and which is kept.
fn run_script(spec: &Spec) -> String {
    let bundle = quote(&spec.bundle.to_string_lossy());
    quote_script(&format!(
        "set -eu\n\
         # What `coffee ios build` assembled: the Rust binary, Assets.car, resources and frameworks.\n\
         dst=\"$TARGET_BUILD_DIR/$CONTENTS_FOLDER_PATH\"\n\
         keep=\"$dst/Info.plist.coffee\"\n\
         mkdir -p \"$dst\"\n\
         if [ -f \"$dst/Info.plist\" ]; then cp -f \"$dst/Info.plist\" \"$keep\"; fi\n\
         /usr/bin/ditto {bundle} \"$dst\"\n\
         if [ -f \"$keep\" ]; then mv -f \"$keep\" \"$dst/Info.plist\"; fi\n\
         rm -f \"$keep\"\n"
    ))
}

/// The shared scheme, so `xcodebuild -scheme <Name>` finds the one target.
fn scheme(spec: &Spec) -> String {
    let name = xml(&spec.name);
    let target = id("Target");
    let reference = format!(
        "<BuildableReference\n               BuildableIdentifier = \"primary\"\n               BlueprintIdentifier = \"{target}\"\n               \
         BuildableName = \"{name}.app\"\n               BlueprintName = \"{name}\"\n               \
         ReferencedContainer = \"container:{name}.xcodeproj\">\n            </BuildableReference>"
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Scheme
   LastUpgradeVersion = "1600"
   version = "1.7">
   <BuildAction
      parallelizeBuildables = "YES"
      buildImplicitDependencies = "YES">
      <BuildActionEntries>
         <BuildActionEntry
            buildForTesting = "YES"
            buildForRunning = "YES"
            buildForProfiling = "YES"
            buildForArchiving = "YES"
            buildForAnalyzing = "YES">
            {reference}
         </BuildActionEntry>
      </BuildActionEntries>
   </BuildAction>
   <TestAction
      buildConfiguration = "Debug"
      selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB"
      selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB"
      shouldUseLaunchSchemeArgsEnv = "YES">
      <Testables>
      </Testables>
   </TestAction>
   <LaunchAction
      buildConfiguration = "Debug"
      selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB"
      selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB"
      launchStyle = "0"
      useCustomWorkingDirectory = "NO"
      ignoresPersistentStateOnLaunch = "NO"
      debugDocumentVersioning = "YES"
      debugServiceExtension = "internal"
      allowLocationSimulation = "YES">
      <BuildableProductRunnable
         runnableDebuggingMode = "0">
         {reference}
      </BuildableProductRunnable>
   </LaunchAction>
   <ProfileAction
      buildConfiguration = "Release"
      shouldUseLaunchSchemeArgsEnv = "YES"
      savedToolIdentifier = ""
      useCustomWorkingDirectory = "NO"
      debugDocumentVersioning = "YES">
      <BuildableProductRunnable
         runnableDebuggingMode = "0">
         {reference}
      </BuildableProductRunnable>
   </ProfileAction>
   <AnalyzeAction
      buildConfiguration = "Debug">
   </AnalyzeAction>
   <ArchiveAction
      buildConfiguration = "Release"
      revealArchiveInOrganizer = "YES">
   </ArchiveAction>
</Scheme>
"#
    )
}

/// A stable 24-hex-digit object identifier: the same project every run, so a regenerated one diffs clean.
fn id(label: &str) -> String {
    let hash = |seed: u64| {
        let mut h = seed;
        for byte in label.bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    };
    format!("{:012X}{:012X}", hash(0xcbf2_9ce4_8422_2325) & 0xffff_ffff_ffff, hash(0x9e37_79b9_7f4a_7c15) & 0xffff_ffff_ffff)
}

/// `text` as a pbxproj string: bare when it can be, quoted and escaped when it can't be.
fn quote(text: &str) -> String {
    let bare = !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/'));
    if bare { text.to_string() } else { format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")) }
}

/// The same escaping for a whole shell script, whose newlines the project file spells `\n`.
fn quote_script(script: &str) -> String {
    let escaped = script.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\t', "\\t");
    format!("\"{escaped}\"")
}

/// XML text with its three characters escaped, for the scheme.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
