pub struct RegistryEntry {
    pub name: &'static str,
    pub description: &'static str,
    pub git: &'static str,
    pub tag_prefix: &'static str,
    pub major: Option<u64>,
    pub dev: bool,
    pub hidden: bool,
    pub companions: &'static [&'static str],
    pub subdir: Option<&'static str>,
    pub targets: &'static [&'static str],
    pub options: &'static [(&'static str, &'static str)],
    pub components: &'static [Component],
    pub build_script: Option<&'static str>,
}

impl RegistryEntry {
    const DEFAULT: RegistryEntry = RegistryEntry {
        name: "",
        description: "",
        git: "",
        tag_prefix: "",
        major: None,
        dev: false,
        hidden: false,
        companions: &[],
        subdir: None,
        targets: &[],
        options: &[],
        components: &[],
        build_script: None,
    };

    pub fn component(&self, name: &str) -> Option<&'static Component> {
        self.components.iter().find(|component| component.name == name)
    }

    pub fn component_names(&self) -> Vec<&'static str> {
        self.components.iter().map(|component| component.name).collect()
    }
}

pub struct Component {
    pub name: &'static str,
    pub description: &'static str,
    pub options: &'static [(&'static str, &'static str)],
    pub requires: &'static [&'static str],
    pub sources: &'static [PinnedSource],
    pub tag_suffix: &'static str,
}

impl Component {
    const DEFAULT: Component = Component { name: "", description: "", options: &[], requires: &[], sources: &[], tag_suffix: "" };
}

pub struct PinnedSource {
    pub name: &'static str,
    pub git: &'static str,
    pub rev: &'static str,
}

const fn backend(name: &'static str, description: &'static str, switch: &'static [(&'static str, &'static str)], requires: &'static [&'static str]) -> Component {
    Component { name, description, options: switch, requires, ..Component::DEFAULT }
}

const IMGUI_COMPONENTS: &[Component] = &[
    Component {
        name: "docking",
        description: "the docking branch, with dockable windows and multiple viewports",
        tag_suffix: "-docking",
        ..Component::DEFAULT
    },
    backend("glfw", "GLFW platform backend", &[("IMGUI_BACKEND_GLFW", "ON")], &["glfw"]),
    backend("sdl3", "SDL3 platform backend", &[("IMGUI_BACKEND_SDL3", "ON")], &["sdl3"]),
    backend("win32", "Win32 platform backend, skipped on other platforms", &[("IMGUI_BACKEND_WIN32", "ON")], &[]),
    backend("opengl3", "OpenGL 3 renderer", &[("IMGUI_BACKEND_OPENGL3", "ON")], &[]),
    backend("vulkan", "Vulkan renderer, loaded through kiln's vulkan (volk)", &[("IMGUI_BACKEND_VULKAN", "ON")], &["vulkan"]),
    backend("sdlgpu3", "SDL3 GPU renderer", &[("IMGUI_BACKEND_SDLGPU3", "ON")], &["sdl3"]),
    backend("sdlrenderer3", "SDL3 2D renderer", &[("IMGUI_BACKEND_SDLRENDERER3", "ON")], &["sdl3"]),
    backend("dx11", "Direct3D 11 renderer, skipped on other platforms", &[("IMGUI_BACKEND_DX11", "ON")], &[]),
    backend("dx12", "Direct3D 12 renderer, skipped on other platforms", &[("IMGUI_BACKEND_DX12", "ON")], &[]),
    Component {
        name: "raylib",
        description: "raylib platform and renderer through rlImGui",
        options: &[("IMGUI_BACKEND_RAYLIB", "ON"), ("RLIMGUI_DIR", "{source:rlimgui}")],
        requires: &["raylib"],
        sources: &[PinnedSource {
            name: "rlimgui",
            git: "https://github.com/raylib-extras/rlImGui",
            rev: "5c17e70e98ae9f50ca94bdcad0e3b3536b46a203",
        }],
        ..Component::DEFAULT
    },
];

pub const REGISTRY: &[RegistryEntry] = &[
    RegistryEntry {
        name: "raylib",
        description: "Simple game programming library (windows, input, 2D/3D drawing, audio)",
        git: "https://github.com/raysan5/raylib",
        targets: &["raylib"],
        options: &[("BUILD_EXAMPLES", "OFF")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "sdl3",
        description: "SDL 3 windowing, input, audio and GPU API",
        git: "https://github.com/libsdl-org/SDL",
        tag_prefix: "release-",
        major: Some(3),
        targets: &["SDL3::SDL3"],
        options: &[
            ("SDL_SHARED", "OFF"),
            ("SDL_STATIC", "ON"),
            ("SDL_TEST_LIBRARY", "OFF"),
            ("SDL_EXAMPLES", "OFF"),
        ],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "glfw",
        description: "Window and input library for OpenGL and Vulkan",
        git: "https://github.com/glfw/glfw",
        targets: &["glfw"],
        options: &[
            ("GLFW_BUILD_EXAMPLES", "OFF"),
            ("GLFW_BUILD_TESTS", "OFF"),
            ("GLFW_BUILD_DOCS", "OFF"),
            ("GLFW_INSTALL", "OFF"),
            ("USE_MSVC_RUNTIME_LIBRARY_DLL", "OFF"),
        ],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "glm",
        description: "Header-only math library matching GLSL",
        git: "https://github.com/g-truc/glm",
        targets: &["glm::glm"],
        options: &[("GLM_BUILD_TESTS", "OFF")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "fmt",
        description: "Fast string formatting",
        git: "https://github.com/fmtlib/fmt",
        targets: &["fmt::fmt"],
        options: &[("FMT_TEST", "OFF"), ("FMT_DOC", "OFF"), ("FMT_INSTALL", "OFF")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "spdlog",
        description: "Fast logging",
        git: "https://github.com/gabime/spdlog",
        tag_prefix: "v",
        targets: &["spdlog::spdlog"],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "entt",
        description: "Entity component system",
        git: "https://github.com/skypjack/entt",
        tag_prefix: "v",
        targets: &["EnTT::EnTT"],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "json",
        description: "nlohmann JSON for modern C++",
        git: "https://github.com/nlohmann/json",
        tag_prefix: "v",
        targets: &["nlohmann_json::nlohmann_json"],
        options: &[("JSON_BuildTests", "OFF")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "box2d",
        description: "2D physics engine",
        git: "https://github.com/erincatto/box2d",
        tag_prefix: "v",
        targets: &["box2d::box2d"],
        options: &[
            ("BOX2D_SAMPLES", "OFF"),
            ("BOX2D_BENCHMARKS", "OFF"),
            ("BOX2D_UNIT_TESTS", "OFF"),
            ("BOX2D_DOCS", "OFF"),
        ],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "jolt",
        description: "Jolt 3D rigid body physics",
        git: "https://github.com/jrouwe/JoltPhysics",
        tag_prefix: "v",
        subdir: Some("Build"),
        targets: &["Jolt"],
        options: &[
            ("TARGET_UNIT_TESTS", "OFF"),
            ("TARGET_HELLO_WORLD", "OFF"),
            ("TARGET_PERFORMANCE_TEST", "OFF"),
            ("TARGET_SAMPLES", "OFF"),
            ("TARGET_VIEWER", "OFF"),
            ("ENABLE_ALL_WARNINGS", "OFF"),
            ("JPH_USE_DX12", "OFF"),
            ("JPH_USE_VK", "OFF"),
            ("JPH_USE_MTL", "OFF"),
        ],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "box3d",
        description: "Box3D 3D physics engine from the author of Box2D",
        git: "https://github.com/erincatto/box3d",
        tag_prefix: "v",
        targets: &["box3d::box3d"],
        options: &[("BOX3D_SAMPLES", "OFF"), ("BOX3D_UNIT_TESTS", "OFF"), ("BOX3D_BENCHMARKS", "OFF"), ("BOX3D_DOCS", "OFF")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "vulkan",
        description: "Vulkan headers with volk to load Vulkan at runtime, no SDK needed (call volkInitialize first)",
        git: "https://github.com/zeux/volk",
        tag_prefix: "vulkan-sdk-",
        companions: &["vulkan-headers"],
        targets: &["volk::volk"],
        options: &[("VOLK_PULL_IN_VULKAN", "ON"), ("VULKAN_HEADERS_INSTALL_DIR", "{source:vulkan-headers}")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "vulkan-headers",
        description: "The Khronos Vulkan headers, added by vulkan",
        git: "https://github.com/KhronosGroup/Vulkan-Headers",
        tag_prefix: "vulkan-sdk-",
        hidden: true,
        targets: &["Vulkan::Headers"],
        options: &[("VULKAN_HEADERS_ENABLE_TESTS", "OFF"), ("VULKAN_HEADERS_ENABLE_INSTALL", "OFF"), ("VULKAN_HEADERS_ENABLE_MODULE", "OFF")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "imgui",
        description: "Dear ImGui immediate mode UI, pick backends with components",
        git: "https://github.com/ocornut/imgui",
        tag_prefix: "v",
        targets: &["imgui::imgui"],
        components: IMGUI_COMPONENTS,
        build_script: Some(include_str!("registry/imgui.cmake")),
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "doctest",
        description: "Light test framework, its main() is included (goes in [dev-dependencies])",
        git: "https://github.com/doctest/doctest",
        tag_prefix: "v",
        dev: true,
        targets: &["doctest::doctest_with_main"],
        options: &[("DOCTEST_WITH_TESTS", "OFF"), ("DOCTEST_NO_INSTALL", "ON")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "catch2",
        description: "Catch2 v3 test framework, its main() is included (goes in [dev-dependencies])",
        git: "https://github.com/catchorg/Catch2",
        tag_prefix: "v",
        major: Some(3),
        dev: true,
        targets: &["Catch2::Catch2WithMain"],
        options: &[("CATCH_INSTALL_DOCS", "OFF"), ("CATCH_INSTALL_EXTRAS", "OFF")],
        ..RegistryEntry::DEFAULT
    },
    RegistryEntry {
        name: "googletest",
        description: "GoogleTest and GoogleMock, gtest_main is included (goes in [dev-dependencies])",
        git: "https://github.com/google/googletest",
        tag_prefix: "v",
        dev: true,
        targets: &["GTest::gtest_main", "GTest::gmock"],
        options: &[("INSTALL_GTEST", "OFF")],
        ..RegistryEntry::DEFAULT
    },
];

pub fn find(name: &str) -> Option<&'static RegistryEntry> {
    REGISTRY.iter().find(|entry| entry.name.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companions_and_components_point_at_real_entries() {
        for entry in REGISTRY {
            for companion_name in entry.companions {
                let companion = find(companion_name).unwrap_or_else(|| panic!("{} names a missing companion {companion_name}", entry.name));
                assert!(companion.hidden, "{companion_name} should be hidden");
                assert_eq!(companion.tag_prefix, entry.tag_prefix, "{companion_name} must share {}'s tag format", entry.name);
            }
        }
        for entry in REGISTRY {
            for component in entry.components {
                for needed in component.requires {
                    assert!(find(needed).is_some_and(|other| !other.hidden), "{} {} needs {needed}, which is not listed", entry.name, component.name);
                }
                for (_, value) in component.options {
                    if let Some(source) = value.strip_prefix("{source:").and_then(|rest| rest.strip_suffix('}')) {
                        assert!(component.sources.iter().any(|pinned| pinned.name == source), "{} {} uses an unknown {source}", entry.name, component.name);
                    }
                }
            }
        }
        let names: Vec<&str> = REGISTRY.iter().map(|entry| entry.name).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(names.len(), unique.len(), "registry names must be unique");
    }
}
