# kiln and LuminaBuildTool

These are migration notes for moving LuminaEngine onto kiln. kiln itself knows nothing about Lumina: everything below is expressed with kiln's general settings in Lumina's own `kiln.toml` files. It was written against LuminaBuildTool as of December 2026 (about 21,000 lines of C#, 61 `.Build.cs` and `.Target.cs` files).

Status is **Done** (kiln has it and it is tested), **Partial** (kiln can express it with a workaround) or **Not yet**.

## How the concepts line up

| Lumina | kiln |
|---|---|
| A module and its `Name.Build.cs` | A project with its own `kiln.toml` |
| The engine tree with all its modules | A workspace, `[workspace] members = [...]` |
| `Name.Target.cs` (Editor, Game, Program, Server) | A `kind = "bin"` project plus features such as `editor` |
| Debug, Development, Shipping | `[profile.debug]`, `[profile.development]`, `[profile.shipping]` |
| `BuildConfiguration.json` features (`auto`, `on`, `off`) and `-Tracy=off` | `[features.tracy] default = ["debug", "development"]` and `-F tracy=off` |
| `if (Target.Platform == ...)` in a rules file | `[build.windows]`, `[build.linux]`, `[build.macos]` and `platform = "windows"` on a dependency |
| `if (LuminaFeatures.IsActive(...))` in a rules file | `feature = "x"` on a dependency, `[build.when.x]`, `[build.without.x]` |
| Plugin modules with `"Type": "Editor"` | `required-features = ["editor"]` |
| Reflector as a `PreBuildTargetNames` entry | `[[generate]] tool = "reflector"` |

## Module rules

| `ModuleRules` | kiln | Status |
|---|---|---|
| `BinaryType = HeaderOnly` | `kind = "lib"` with no sources | Done |
| `BinaryType = StaticLibrary` | `kind = "lib"` | Done |
| `BinaryType = SharedLibrary` with `<NAME>_API` | `kind = "shared"`, `RUNTIME_API` defined as dllexport, dllimport or visibility | Done |
| `BinaryType = ConsoleApplication` | `kind = "bin"` | Done |
| `BinaryType = WindowedApplication` | `link-flags` under `[build.windows]` (`/SUBSYSTEM:WINDOWS`, `-mwindows`) | Partial |
| `HostType = Editor` and `ExcludedTargetTypes` | `required-features = ["editor"]` | Done |
| `PublicIncludePaths`, `PrivateIncludePaths` | `include`, `private-include` | Done |
| `PublicSystemIncludePaths` | Not yet for kiln's own projects (external CMake dependencies are already system includes) | Not yet |
| `PublicDefinitions`, `PrivateDefinitions` | `public-defines`, `defines` | Done |
| `PublicDependencyModuleNames`, `PrivateDependencyModuleNames` | `[dependencies]`, with `private = true` for private ones | Done |
| `BuildOrderDependencyModuleNames` | | Not yet |
| `PublicSystemLibraries`, `PublicAdditionalLibraries`, `PublicLibraryPaths` | `libs`, `lib-dirs` (libraries found in `lib-dirs` are linked by full path so a new SDK relinks) | Done |
| `PublicDelayLoadDLLs` | `delay-load` (MSVC) | Done |
| `SourceDirectories`, `bRootSourceFiles`, `ExtraSourceFiles`, `bUseExplicitSourceList` | `sources` (globs, folders or exact files) | Done |
| `ExcludedSourceDirectories`, `ExcludedSourcePathFragments` | `exclude` | Done |
| `bUseUnityBuild`, `ExcludeFromUnity` | `unity`, `unity-batch`, `[build.files."X.cpp"] unity = false` | Done |
| `PerImageSourceFiles` | | Not yet |
| `ForceIncludeFiles` | `force-include` | Done |
| `PrecompiledHeader(Header, Source)` | `pch` (CMake makes the source itself) | Done |
| `PrivateCompilerOptions`, `PrivateLinkerOptions` | `flags`, `link-flags` | Done |
| `AddPerFileOption` | `[build.files."CpuCheck.cpp"] flags = [...]` | Done |
| `Warnings.Set(...)`, `FatalWarnings`, `DisabledWarnings` | Raw compiler flags per platform. There is no cross-compiler warning vocabulary like `CompilerWarning.ShadowLocal` | Partial |
| `bEnableReflection`, `ReflectionGeneratorOptions` | `[[generate]]`, see the Reflector section | Partial |
| `bCompileAsC` | `lang = "c"` | Done |
| `bEnableRtti`, `bEnableExceptions` | `rtti`, `exceptions` | Done |
| `CppStandardOverride` | `std` (26 maps to `c++latest`-level support) | Done |
| `AddRuntimeDependency(path, bOptional)` | `runtime-files`, `optional-runtime-files` | Done |
| `TestDependencyModuleNames` | `[dev-dependencies]` | Done |
| `bEnableTestReflection` | | Not yet |
| `bIsThirdParty` | `export-macro = false`, `warnings = false` | Done |

## Target rules

| `TargetRules` | kiln | Status |
|---|---|---|
| `Type` (Editor, Game, Program, Server) | Features (`-F editor`) plus `required-features` | Done |
| `Configuration` | `--profile <name>` | Done |
| `bMonolithic` | `monolithic = true` in a profile, shared projects become static and `_API` macros go empty | Done |
| `OutputSuffix` (`Lumina-Editor-Development.exe`) | `suffix` on profiles and features | Done |
| `LaunchModuleName`, `ExtraModuleNames` | The program project and its dependencies; workspace builds include every member | Done |
| `bEnforceModuleLayering`, `ForbidDependency` | `forbid = [{ project, dependency, reason }]` under `[workspace]`, checked through the whole graph | Done |
| `GlobalDefinitions`, `GlobalCompilerOptions` | `defines` and `flags` on profiles, `defines` on features | Done |
| Debug, Development and Shipping defaults per target type | `kiln profile add development --inherits release --debug-info --suffix -Development` | Done |
| `GlobalLinkerOptions` | | Not yet |
| `PreBuildTargetNames` | `[[generate]] tool = "..."`, the tool is built first | Done |
| `RequiredTargetNames` | | Not yet |
| `AddManagedProject` (LuminaSharp) | A `[[generate]] command = "dotnet"` step can build it, but its output is not C++ | Partial |
| `bIsStartupTarget`, debugger command, arguments and working directory | `default-run`; debugger settings need IDE project generation | Partial |
| `EnabledPlugins`, `DisabledPlugins` | Members plus features; `.lplugin` and `.lproject` files are not read | Partial |
| `bUseUnityBuild`, `MinFilesForUnityBuild`, `UnityBuildBytesPerFile` | `unity` on profiles and projects, `unity-batch` counts files | Partial |
| `bAdaptiveUnityBuild` | | Not yet |
| `bDebugSymbols`, `bLinkTimeCodeGeneration` | `debug-info`, `lto` | Done |
| `bIncrementalLinking` | CMake's default per build type | Done |
| `bUseDynamicCrt`, `bUseDebugCrt` | Chosen automatically: dynamic when the build has shared projects, static otherwise | Partial |
| `CppStandard`, `VectorExtensions` | `std`, and `flags` such as `/arch:AVX2` and `-mavx2` | Partial |
| `bHotPatchable`, `ForceInlineHint`, `Pgo` | Flags only | Not yet |
| `bWarningsAsErrors`, `WarningLevel` | Flags only | Not yet |
| `OutputDirectoryOverride` (`Binaries/Windows64`) | `[output] dir = "Binaries/Windows64"` or a profile's `output-dir` | Done |

## Tool modes

| LuminaBuildTool mode | kiln | Status |
|---|---|---|
| `Build` | `kiln build` | Done |
| `Run`, `Launch`, `Open` | `kiln run` | Partial |
| `Test` | `kiln test` with googletest, doctest or Catch2 | Done |
| `Clean` | `kiln clean` | Done |
| `Setup` (fetch `External/` SDKs) | Git dependencies only, no archive downloads | Not yet |
| `GenerateProjectFiles` (`Lumina.slnx`) | `compile_commands.json` for clangd; Visual Studio and Rider can open `target/kiln` as a CMake project | Partial |
| `Package` | | Not yet |
| `Tidy` | `kiln fmt` formats; clang-tidy is not wired | Partial |
| `Profile`, `Query`, `Includes`, `Deps`, `UnityConflicts`, `SwitchEngine` | | Not yet |

## The Reflector

kiln's `[[generate]]` step builds a workspace program first, then runs it for one module. kiln passes the module's description as a JSON file (name, kind, root, output folder, profile, features, defines, include dirs, sources and headers), compiles whatever source files the tool writes into the module, and adds the output folder to the module's include path. It reruns only when the tool, its arguments or any watched file changes.

Lumina's Reflector differs in two ways that need work before a swap:

1. It reads its own document from stdin, covering every reflected module at once, and writes into `Intermediates/Reflection` with a fixed shard count. Either the Reflector gains a mode that reads kiln's per-module description, or kiln gains a workspace-wide generate step that sees every module together.
2. It also writes the C# bindings and an engine reflection manifest that game projects read. Those outputs need a home in kiln's layout.

## What a swap still needs, in order

1. A Reflector adapter, or a workspace-wide `[[generate]]` (see above).
2. A small program in the engine workspace that writes the `.modules` manifest with its BuildId, run as a workspace `[[post-build]]` step with `{artifact:<module>}` arguments. kiln has the step mechanism; the manifest format stays Lumina's own.
3. Archive downloads for `External/` (Slang, the Vulkan SDK, .NET), the job `Setup` does today.
4. A cross-compiler warning vocabulary, since `CompilerWarning.ShadowLocal` and friends are used in nearly every module.
5. Global linker options, `RequiredTargetNames`, `BuildOrderDependencyModuleNames` and system include paths for kiln's own projects.
6. Visual Studio solution generation with debugger settings, or a decision to rely on the IDEs' CMake support.
7. Packaging, and the analysis modes.

## Proven by a test workspace

A workspace shaped like Lumina was built and run with MinGW GCC 16, MSVC (Visual Studio 2026) and clang 21. It has a C third-party library with platform-specific sources, a prebuilt SDK DLL with an import library and delay-loading, a shared runtime with a precompiled header, unity builds, a file kept out of unity with its own flag, a force-include, RTTI off and Reflector-style code generation, a shared editor that only builds with `-F editor`, a code generator program, and a game. It was checked in Debug, Development and Shipping (monolithic with LTO), with googletest tests, a layering rule and Lumina-style names such as `runtime-Editor-Debug.dll`.
