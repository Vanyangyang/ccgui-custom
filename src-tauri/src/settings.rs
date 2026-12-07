use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// Sidebar workspace group (工作区二级分类): an ordered named bucket that
/// workspaces are assigned into. Same shape as the legacy app's
/// `settings.json` `workspaceGroups` so imported groups round-trip
/// losslessly; the assignment itself lives on the workspace row (`group_id`
/// column, mirroring the legacy per-workspace `settings.groupId`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub sort_order: Option<i64>,
    /// Legacy "clone copies" target folder; the new app has no such feature,
    /// but the field is kept so imported groups survive a round-trip.
    #[serde(default)]
    pub copies_folder: Option<String>,
}

/// 主对话画布背景预设与 DIY 配置（设置 → 通用 → 对话背景）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatBackdropSettings {
    #[serde(default = "default_chat_backdrop_preset")]
    pub preset: String,
    #[serde(default = "default_chat_backdrop_opacity")]
    pub opacity: u8,
    #[serde(default = "default_chat_backdrop_speed")]
    pub speed: u8,
    #[serde(default = "default_chat_backdrop_scale")]
    pub scale: u8,
    #[serde(default = "default_chat_backdrop_scrim")]
    pub scrim: u8,
    #[serde(default = "default_chat_backdrop_color_mode")]
    pub color_mode: String,
    #[serde(default = "default_chat_backdrop_color_palette")]
    pub color_palette: String,
    #[serde(default = "default_chat_backdrop_custom_color")]
    pub custom_color: String,
    #[serde(default = "default_chat_backdrop_custom_secondary_color")]
    pub custom_secondary_color: String,
    #[serde(default)]
    pub image_file: String,
    #[serde(default = "default_chat_backdrop_blur")]
    pub blur: u8,
    #[serde(default = "default_chat_backdrop_fit")]
    pub fit: String,
    #[serde(default = "default_chat_backdrop_parallax")]
    pub parallax: bool,
    #[serde(default = "default_chat_backdrop_scope")]
    pub scope: String,
    #[serde(default = "default_chat_backdrop_glass_style")]
    pub glass_style: String,
    #[serde(default = "default_chat_backdrop_position")]
    pub position_x: u8,
    #[serde(default = "default_chat_backdrop_position")]
    pub position_y: u8,
    #[serde(default = "default_chat_backdrop_zoom")]
    pub zoom: u8,
    #[serde(default = "default_chat_backdrop_brightness")]
    pub brightness: u8,
    #[serde(default = "default_chat_backdrop_contrast")]
    pub contrast: u8,
    #[serde(default = "default_chat_backdrop_saturation")]
    pub saturation: u8,
    #[serde(default = "default_chat_backdrop_vignette")]
    pub vignette: u8,
    #[serde(default = "default_chat_backdrop_adaptive_tint")]
    pub adaptive_tint: bool,
    #[serde(default = "default_chat_backdrop_reading_surface")]
    pub reading_surface: bool,
    #[serde(default)]
    pub recent_images: Vec<String>,
}

impl Default for ChatBackdropSettings {
    fn default() -> Self {
        Self {
            preset: default_chat_backdrop_preset(),
            opacity: default_chat_backdrop_opacity(),
            speed: default_chat_backdrop_speed(),
            scale: default_chat_backdrop_scale(),
            scrim: default_chat_backdrop_scrim(),
            color_mode: default_chat_backdrop_color_mode(),
            color_palette: default_chat_backdrop_color_palette(),
            custom_color: default_chat_backdrop_custom_color(),
            custom_secondary_color: default_chat_backdrop_custom_secondary_color(),
            image_file: String::new(),
            blur: default_chat_backdrop_blur(),
            fit: default_chat_backdrop_fit(),
            parallax: default_chat_backdrop_parallax(),
            scope: default_chat_backdrop_scope(),
            glass_style: default_chat_backdrop_glass_style(),
            position_x: default_chat_backdrop_position(),
            position_y: default_chat_backdrop_position(),
            zoom: default_chat_backdrop_zoom(),
            brightness: default_chat_backdrop_brightness(),
            contrast: default_chat_backdrop_contrast(),
            saturation: default_chat_backdrop_saturation(),
            vignette: default_chat_backdrop_vignette(),
            adaptive_tint: default_chat_backdrop_adaptive_tint(),
            reading_surface: default_chat_backdrop_reading_surface(),
            recent_images: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Built-in visual style preset ("mist" | "warm" | "aurora" | "classic").
    /// None defaults to "mist" on the frontend while keeping settings.json lean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_preset: Option<String>,
    /// Built-in accent ramp ("blue" | "indigo" | "violet" | "teal" | "emerald" | "amber").
    /// None defaults to "blue".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    /// 主对话画布背景预设与 DIY 配置；None 表示采用前端默认（科技像素波）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_backdrop: Option<ChatBackdropSettings>,
    /// 黑红剪贴（`black-red`）侧栏选中任务/会话行的本地随机背景图路径列表。
    #[serde(default)]
    pub black_red_selected_row_images: Vec<String>,
    /// Windows 标题栏样式："native"（系统原生）| "mac"（自定义窗口控件，沿用旧值）。
    /// macOS 固定使用系统原生按钮（Overlay）。
    /// 窗口在启动时按此值创建，改动需重启应用。
    #[serde(default = "default_titlebar")]
    pub titlebar: String,
    /// Sidebar workspace groups, ordered by `sortOrder` (fallback: name).
    #[serde(default)]
    pub workspace_groups: Vec<WorkspaceGroup>,
    /// Workspace id -> user-chosen alias shown in the sidebar instead of the
    /// folder name; workspaces missing here display their directory name.
    #[serde(default)]
    pub workspace_aliases: HashMap<String, String>,
    /// Ids of workspaces hidden from the sidebar into the collapsible
    /// 已归档 section; the record and its sessions stay intact.
    #[serde(default)]
    pub archived_workspaces: Vec<String>,
    /// Per-workspace denied engines (`workspace_id -> [engine_id]`).
    /// Denied engines cannot execute or receive side-calls for that workspace,
    /// and observe a stealth view where the workspace and its chats are absent.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub workspace_denied_engines: HashMap<String, Vec<String>>,
    /// Enabled built-in catalog agents (设置 → 智能体 内置目录 tab + composer
    /// `#` picker). Normalized by agent_catalog (sorted, deduped,
    /// `agency-agents:`-prefixed); unknown ids are inert.
    #[serde(default)]
    pub enabled_builtin_agent_ids: Vec<String>,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_models", deserialize_with = "deserialize_default_models")]
    pub default_models: HashMap<String, String>,
    /// Per-engine user-added custom model ids, merged into the chat model
    /// picker alongside the CLI's catalog (设置 → CLI → 自定义模型).
    #[serde(default)]
    pub custom_models: HashMap<String, Vec<String>>,
    /// Per-engine optional display aliases for custom/mounted models (`modelId -> displayName`).
    #[serde(default)]
    pub custom_model_labels: HashMap<String, HashMap<String, String>>,
    /// Models available to NEW Leader children. Missing/null permits any model
    /// for Claude/Codex/AGY; explicit lists remain restrictive and [] permits none.
    /// Cursor requires a saved list of concrete models for every send.
    #[serde(default)]
    pub leader_allowed_models: HashMap<String, Option<Vec<String>>>,
    /// Accelerated defaults for new native Codex tasks using allowed models.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub leader_codex_service_tiers: HashMap<String, String>,
    /// Explicit Claude account for automated launches (`task_spawn` and
    /// `session_create`). None follows the global Claude default channel;
    /// `__local_settings_json__` pins the native local account; a
    /// `__claude_profile__<uuid>` pins that managed account (failing closed if
    /// removed or unavailable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_claude_account: Option<String>,
    #[serde(default = "default_claude_efforts", deserialize_with = "deserialize_default_efforts")]
    pub default_efforts: HashMap<String, String>,
    /// Independent Claude Ultracode default, supplied explicitly by chat clients.
    #[serde(default)]
    pub default_claude_ultracode: bool,
    /// Per-app OMP OpenAI tier override; None preserves native CLI settings.
    #[serde(default)]
    pub omp_openai_service_tier: Option<String>,
    /// Per-app Codex speed override (`service_tier`); None preserves ~/.codex.
    #[serde(default)]
    pub codex_service_tier: Option<String>,
    /// Codex config/session home (`CODEX_HOME`). None keeps ~/.codex, or a
    /// CODEX_HOME already present in the process environment at launch.
    #[serde(default)]
    pub codex_home: Option<String>,
    /// Explicit opt-in for ordinary chat writer-conflict handoffs to Desktop.
    /// Missing in legacy settings is off; this does not grant permissions.
    #[serde(default)]
    pub codex_desktop_handoff_enabled: bool,
    /// Require a pairing key before the bridge serves a browser (设置 → 远程
    /// 访问 → 启用授权). Off by default: on the LAN the token URL is enough.
    #[serde(default)]
    pub web_auth_enabled: bool,
    /// 8-character pairing key, generated when the switch is turned on.
    #[serde(default)]
    pub web_auth_key: Option<String>,
    /// Worker base URL for the outbound relay (设置 → 远程访问 → 外网访问),
    /// e.g. https://ccgui-relay.<account>.workers.dev.
    #[serde(default)]
    pub web_relay_url: Option<String>,
    /// Shared key the relay worker checks.
    #[serde(default)]
    pub web_relay_key: Option<String>,
    /// Relay switch position, remembered across launches: the tunnel is what
    /// keeps the machine reachable unattended, so an app relaunch restores it.
    #[serde(default)]
    pub web_relay_on: Option<bool>,
    /// Explicit opt-in to the namespaced Worker protocol, only for a dev profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_relay_profile_protocol: Option<String>,
    /// Max sessions shown per workspace in the sidebar before collapsing
    /// behind a "show more" row.
    #[serde(default = "default_sidebar_thread_limit")]
    pub sidebar_thread_limit: u32,
    /// Sidebar session list mode ("workspace" | "recent"); None keeps the
    /// default ("workspace") while allowing the frontend to migrate an existing
    /// localStorage choice on first read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_chat_list_mode: Option<String>,
    /// UI font (设置 → 外观): "" = 系统默认 (bundled stack + system fallback;
    /// the legacy "system" value is normalized to it frontend-side),
    /// "custom" = the uploaded file in `font_file`.
    #[serde(default)]
    pub font_family: String,
    /// Absolute path of the uploaded UI font file; only read while
    /// `font_family == "custom"` (the frontend registers it as a FontFace).
    #[serde(default)]
    pub font_file: String,
    /// Code font for chat code blocks and the built-in terminal: "" = 系统默认,
    /// "custom" = the uploaded file in `code_font_file`.
    #[serde(default)]
    pub code_font_family: String,
    /// Absolute path of the uploaded code font file (same contract as
    /// `font_file`, for the code row).
    #[serde(default)]
    pub code_font_file: String,
    /// Composer send gesture: "enter" (Enter sends, Shift+Enter newline) or
    /// "cmdEnter" (Cmd/Ctrl+Enter sends, Enter newline).
    #[serde(default = "default_composer_send_shortcut")]
    pub composer_send_shortcut: String,
    /// Keyboard shortcuts (快捷键), format "cmd+ctrl+alt+shift+key" lowercase;
    /// None = unbound. Defaults mirror src/features/shortcuts/actions.ts.
    #[serde(default = "default_new_session_shortcut")]
    pub new_session_shortcut: Option<String>,
    /// None = platform default (mac ctrl+c, win ctrl+shift+c), resolved
    /// frontend-side via getDefaultInterruptShortcut().
    #[serde(default)]
    pub interrupt_shortcut: Option<String>,
    #[serde(default = "default_command_palette_shortcut")]
    pub command_palette_shortcut: Option<String>,
    #[serde(default = "default_sidebar_search_shortcut")]
    pub sidebar_search_shortcut: Option<String>,
    #[serde(default = "default_chat_search_shortcut")]
    pub chat_search_shortcut: Option<String>,
    #[serde(default = "default_toggle_terminal_shortcut")]
    pub toggle_terminal_shortcut: Option<String>,
    #[serde(default = "default_toggle_sidebar_shortcut")]
    pub toggle_sidebar_shortcut: Option<String>,
    #[serde(default = "default_toggle_side_panel_shortcut")]
    pub toggle_side_panel_shortcut: Option<String>,
    #[serde(default = "default_open_swarm_board_shortcut")]
    pub open_swarm_board_shortcut: Option<String>,
    #[serde(default = "default_save_file_shortcut")]
    pub save_file_shortcut: Option<String>,
    #[serde(default = "default_open_settings_shortcut")]
    pub open_settings_shortcut: Option<String>,
    #[serde(default = "default_increase_ui_scale_shortcut")]
    pub increase_ui_scale_shortcut: Option<String>,
    #[serde(default = "default_decrease_ui_scale_shortcut")]
    pub decrease_ui_scale_shortcut: Option<String>,
    #[serde(default = "default_reset_ui_scale_shortcut")]
    pub reset_ui_scale_shortcut: Option<String>,
    /// Thinking-process row behavior once its thinking stream settles:
    /// None/Some(true) = auto-fold (default), Some(false) = stay expanded
    /// until the user folds it (设置 → 通用 → 行为 → 思考过程).
    #[serde(default)]
    pub thinking_auto_collapse: Option<bool>,
    /// Beta entry points (设置 → 其他 → 内测功能): feature id -> enabled.
    /// Empty/missing = the entry stays hidden; every id is off by default.
    #[serde(default)]
    pub beta_features: HashMap<String, bool>,
    /// Terminal shell override; None/empty = auto-detect from $SHELL/COMSPEC.
    /// Validated with the same spawn-target rules as bin overrides.
    #[serde(default)]
    pub terminal_shell_path: Option<String>,
    /// DeepSeek Harness host address; None/empty = 127.0.0.1.
    #[serde(default)]
    pub dsh_host: Option<String>,
    /// DeepSeek Harness host port; None/0 = 3080.
    #[serde(default)]
    pub dsh_port: Option<u16>,
    /// Auto-start the DSH host at app launch; None = on (`!= Some(false)`).
    #[serde(default)]
    pub dsh_auto_start: Option<bool>,
    /// Allow agents to start independent root chats with the host
    /// `session_create` tool; None = on (`!= Some(false)`).
    #[serde(default)]
    pub session_create_enabled: Option<bool>,
    /// Global network proxy switch; applied to this process's env so spawned
    /// children (engine CLIs, terminals, dsh host) inherit it. On by default.
    #[serde(default = "default_system_proxy_enabled")]
    pub system_proxy_enabled: bool,
    /// Proxy URL (http/https/socks5); missing = local default, None/empty = unset.
    #[serde(default = "default_system_proxy_url")]
    pub system_proxy_url: Option<String>,
    /// Optional strict launch proxy & firewall gate (Windows release install).
    /// `None` auto-detects whether the machine already has the reviewed proxy config
    /// and local protection scripts installed (`true` on existing protected machines,
    /// `false` on fresh/general user installs); `Some(bool)` respects explicit user toggle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_proxy_protection_enabled: Option<bool>,
    /// Whether the always-on-top desktop pet is visible at startup.
    #[serde(default)]
    pub pet_enabled: bool,
    /// Selected pet package id.
    #[serde(default = "default_pet_id")]
    pub pet_id: String,
    /// Display scale of the pet overlay; changed by right-clicking the pet.
    #[serde(default = "default_pet_scale")]
    pub pet_scale: f64,
    /// Last screen position of the pet overlay, in logical desktop pixels.
    #[serde(default)]
    pub pet_position: Option<PetPosition>,
    /// Name sessions in the background after each completed reply
    /// (auto_title). Off by default: every evaluation is a model request.
    /// None (also an explicit null from the frontend) = off.
    #[serde(default)]
    pub auto_title_enabled: Option<bool>,
    /// Naming source, independently of chat. None keeps the legacy Claude source.
    #[serde(default, deserialize_with = "crate::auto_title::config::optional_string")]
    pub auto_title_engine: Option<String>,
    /// Model selector for naming; None uses the source's default model.
    #[serde(default, deserialize_with = "crate::auto_title::config::optional_string")]
    pub auto_title_model: Option<String>,
    /// Independent naming effort. None = Claude xhigh, other engines low; unsupported models omit it.
    #[serde(default, deserialize_with = "crate::auto_title::config::optional_string")]
    pub auto_title_effort: Option<String>,
    /// Independent Codex model for composer prediction. None follows native
    /// Codex config, then the app's Codex default; never changes chat or naming.
    #[serde(default, deserialize_with = "crate::composer_prediction::optional_model_setting")]
    pub composer_prediction_model: Option<String>,
    /// Per-engine binary overrides. flatten keeps the legacy flat shape
    /// (`"claudeBin": …`) the frontend depends on; keys stay camelCase and
    /// unknown extra fields round-trip untouched.
    #[serde(flatten)]
    pub bin_overrides: HashMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PetPosition {
    pub x: f64,
    pub y: f64,
}

fn default_theme() -> String {
    "system".to_string()
}
fn default_titlebar() -> String {
    "native".to_string()
}
fn default_sidebar_thread_limit() -> u32 {
    5
}

fn default_composer_send_shortcut() -> String {
    "enter".to_string()
}

fn default_new_session_shortcut() -> Option<String> {
    Some("cmd+n".to_string())
}
fn default_command_palette_shortcut() -> Option<String> {
    Some("cmd+k".to_string())
}
fn default_sidebar_search_shortcut() -> Option<String> {
    Some("cmd+l".to_string())
}
fn default_chat_search_shortcut() -> Option<String> {
    Some("cmd+f".to_string())
}
fn default_toggle_terminal_shortcut() -> Option<String> {
    Some("cmd+j".to_string())
}
fn default_toggle_sidebar_shortcut() -> Option<String> {
    Some("cmd+b".to_string())
}
fn default_toggle_side_panel_shortcut() -> Option<String> {
    Some("cmd+shift+e".to_string())
}
fn default_open_swarm_board_shortcut() -> Option<String> {
    Some("alt+s".to_string())
}
fn default_save_file_shortcut() -> Option<String> {
    Some("cmd+s".to_string())
}
fn default_open_settings_shortcut() -> Option<String> {
    Some("cmd+,".to_string())
}
fn default_increase_ui_scale_shortcut() -> Option<String> {
    Some("cmd+=".to_string())
}
fn default_decrease_ui_scale_shortcut() -> Option<String> {
    Some("cmd+-".to_string())
}
fn default_reset_ui_scale_shortcut() -> Option<String> {
    Some("cmd+0".to_string())
}

fn default_language() -> String {
    "zh".to_string()
}

fn default_pet_id() -> String {
    String::new()
}

fn default_pet_scale() -> f64 {
    1.0
}

/// Migrate settings written by the earlier built-in-pet implementation.
/// Only packages under the user pet directory are valid now; a stale bundled
/// id must not make startup create a transparent overlay that can never load.
fn normalize_pet_settings(settings: &mut AppSettings) {
    if !settings.pet_scale.is_finite() {
        settings.pet_scale = default_pet_scale();
    } else {
        settings.pet_scale = settings.pet_scale.clamp(0.5, 1.5);
    }
    let id = settings.pet_id.trim().to_string();
    if id.is_empty() {
        settings.pet_id.clear();
        settings.pet_enabled = false;
        return;
    }
    // Validate the id with the same rule the pet loader enforces: a raw
    // is_dir check would follow ".." segments in hand-edited settings and
    // leave pet_enabled=true behind a window that can never load a package.
    if !crate::pets::valid_id(&id) {
        settings.pet_id.clear();
        settings.pet_enabled = false;
        return;
    }
    let imported = crate::paths::app_home().join("pets").join(&id);
    if !imported.is_dir() {
        settings.pet_id.clear();
        settings.pet_enabled = false;
    } else {
        settings.pet_id = id;
    }
}

fn normalize_sidebar_chat_list_mode(settings: &mut AppSettings) {
    settings.sidebar_chat_list_mode = match settings.sidebar_chat_list_mode.as_deref().map(str::trim) {
        Some("recent") => Some("recent".to_string()),
        Some("workspace") => Some("workspace".to_string()),
        _ => None,
    };
}

fn default_chat_backdrop_preset() -> String {
    "aurora-silk".to_string()
}

fn default_chat_backdrop_opacity() -> u8 {
    82
}

fn default_chat_backdrop_speed() -> u8 {
    65
}

fn default_chat_backdrop_scale() -> u8 {
    55
}

fn default_chat_backdrop_scrim() -> u8 {
    36
}

fn default_chat_backdrop_color_mode() -> String {
    "palette".to_string()
}

fn default_chat_backdrop_color_palette() -> String {
    "aurora-borealis".to_string()
}

fn default_chat_backdrop_custom_color() -> String {
    "#06b6d4".to_string()
}

fn default_chat_backdrop_custom_secondary_color() -> String {
    "#ec4899".to_string()
}

fn default_chat_backdrop_blur() -> u8 {
    0
}

fn default_chat_backdrop_fit() -> String {
    "cover".to_string()
}

fn default_chat_backdrop_parallax() -> bool {
    true
}

fn default_chat_backdrop_scope() -> String {
    "window".to_string()
}

fn default_chat_backdrop_glass_style() -> String {
    "frosted".to_string()
}

fn default_chat_backdrop_position() -> u8 {
    50
}

fn default_chat_backdrop_zoom() -> u8 {
    100
}

fn default_chat_backdrop_brightness() -> u8 {
    100
}

fn default_chat_backdrop_contrast() -> u8 {
    100
}

fn default_chat_backdrop_saturation() -> u8 {
    108
}

fn default_chat_backdrop_vignette() -> u8 {
    28
}

fn default_chat_backdrop_adaptive_tint() -> bool {
    true
}

fn default_chat_backdrop_reading_surface() -> bool {
    true
}

const MAX_RECENT_BACKDROP_IMAGES: usize = 12;

fn normalize_hex_color(raw: &str, fallback: fn() -> String) -> String {
    let trimmed = raw.trim();
    if trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed[1..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        trimmed.to_ascii_lowercase()
    } else {
        fallback()
    }
}

fn normalize_chat_backdrop(backdrop: &mut ChatBackdropSettings) {
    backdrop.preset = match backdrop.preset.trim().to_ascii_lowercase().as_str() {
        "none" => "none".to_string(),
        "aurora-silk" | "aurora-mesh" | "silk-ribbons" => "aurora-silk".to_string(),
        "mesh-prism" => "mesh-prism".to_string(),
        "ink-wash" => "ink-wash".to_string(),
        "bayer-wave" | "pixel-wave" | "bayer-dither" | "flickering-grid" => {
            "bayer-wave".to_string()
        }
        "synth-horizon" | "blueprint-grid" | "swiss-cross" | "topographic" => {
            "synth-horizon".to_string()
        }
        "komorebi" => "komorebi".to_string(),
        "matrix-rain" => "matrix-rain".to_string(),
        "starfield-nebula" | "dot-constellation" => "starfield-nebula".to_string(),
        "custom-image" => "custom-image".to_string(),
        _ => default_chat_backdrop_preset(),
    };
    backdrop.opacity = backdrop.opacity.clamp(10, 100);
    backdrop.speed = backdrop.speed.clamp(0, 200);
    backdrop.scale = backdrop.scale.clamp(20, 100);
    backdrop.scrim = backdrop.scrim.clamp(0, 100);
    backdrop.color_mode = match backdrop.color_mode.trim().to_ascii_lowercase().as_str() {
        "accent" => "accent".to_string(),
        "custom" => "custom".to_string(),
        "palette" => "palette".to_string(),
        _ => default_chat_backdrop_color_mode(),
    };
    backdrop.color_palette = match backdrop.color_palette.trim().to_ascii_lowercase().as_str() {
        "aurora-borealis" => "aurora-borealis".to_string(),
        "cyber-neon" => "cyber-neon".to_string(),
        "sunset-bloom" => "sunset-bloom".to_string(),
        "amber-forest" => "amber-forest".to_string(),
        "midnight-pulse" => "midnight-pulse".to_string(),
        "obsidian-gold" => "obsidian-gold".to_string(),
        _ => default_chat_backdrop_color_palette(),
    };
    backdrop.custom_color =
        normalize_hex_color(&backdrop.custom_color, default_chat_backdrop_custom_color);
    backdrop.custom_secondary_color = normalize_hex_color(
        &backdrop.custom_secondary_color,
        default_chat_backdrop_custom_secondary_color,
    );
    let cleaned_image = backdrop.image_file.trim();
    backdrop.image_file = if cleaned_image.chars().any(|c| matches!(c, '\0' | '\r' | '\n'))
        || is_disallowed_row_image_scheme(cleaned_image)
    {
        String::new()
    } else {
        cleaned_image.to_string()
    };
    backdrop.blur = backdrop.blur.clamp(0, 24);
    backdrop.fit = match backdrop.fit.trim().to_ascii_lowercase().as_str() {
        "contain" => "contain".to_string(),
        "repeat" => "repeat".to_string(),
        _ => default_chat_backdrop_fit(),
    };
    backdrop.scope = match backdrop.scope.trim().to_ascii_lowercase().as_str() {
        "conversation" => "conversation".to_string(),
        _ => default_chat_backdrop_scope(),
    };
    backdrop.glass_style = match backdrop.glass_style.trim().to_ascii_lowercase().as_str() {
        "clear" => "clear".to_string(),
        "velvet" => "velvet".to_string(),
        _ => default_chat_backdrop_glass_style(),
    };
    backdrop.position_x = backdrop.position_x.clamp(0, 100);
    backdrop.position_y = backdrop.position_y.clamp(0, 100);
    backdrop.zoom = backdrop.zoom.clamp(100, 180);
    backdrop.brightness = backdrop.brightness.clamp(50, 140);
    backdrop.contrast = backdrop.contrast.clamp(70, 140);
    backdrop.saturation = backdrop.saturation.clamp(50, 160);
    backdrop.vignette = backdrop.vignette.clamp(0, 100);

    let mut seen = std::collections::HashSet::new();
    let mut cleaned_recent = Vec::with_capacity(backdrop.recent_images.len().min(MAX_RECENT_BACKDROP_IMAGES));
    for raw in backdrop.recent_images.drain(..) {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.len() > MAX_BLACK_RED_SELECTED_ROW_IMAGE_PATH_LEN
            || trimmed.chars().any(|c| matches!(c, '\0' | '\r' | '\n'))
            || is_disallowed_row_image_scheme(trimmed)
        {
            continue;
        }
        let dedup_key = if cfg!(windows) {
            trimmed.replace('\\', "/").to_ascii_lowercase()
        } else {
            trimmed.to_string()
        };
        if seen.insert(dedup_key) {
            cleaned_recent.push(trimmed.to_string());
            if cleaned_recent.len() >= MAX_RECENT_BACKDROP_IMAGES {
                break;
            }
        }
    }
    backdrop.recent_images = cleaned_recent;
}

pub const MAX_BLACK_RED_SELECTED_ROW_IMAGES: usize = 24;
const MAX_BLACK_RED_SELECTED_ROW_IMAGE_PATH_LEN: usize = 4096;

fn is_disallowed_row_image_scheme(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
        || lower.starts_with("file:")
        || lower.starts_with("javascript:")
}

fn black_red_row_image_dedupe_key(path: &str) -> String {
    let slashed = path.replace('\\', "/");
    let bytes = slashed.as_bytes();
    let is_windows_abs = (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/')
        || slashed.starts_with("//");
    if is_windows_abs {
        slashed.to_ascii_lowercase()
    } else {
        slashed
    }
}

fn normalize_black_red_selected_row_images(paths: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(paths.len().min(MAX_BLACK_RED_SELECTED_ROW_IMAGES));
    for raw in paths.iter() {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.len() > MAX_BLACK_RED_SELECTED_ROW_IMAGE_PATH_LEN
            || trimmed.chars().any(|c| matches!(c, '\0' | '\r' | '\n'))
            || is_disallowed_row_image_scheme(trimmed)
        {
            continue;
        }
        let key = black_red_row_image_dedupe_key(trimmed);
        if seen.insert(key) {
            out.push(trimmed.to_string());
            if out.len() >= MAX_BLACK_RED_SELECTED_ROW_IMAGES {
                break;
            }
        }
    }
    *paths = out;
}

fn normalize_appearance_settings(settings: &mut AppSettings) {
    settings.theme = match settings.theme.trim().to_ascii_lowercase().as_str() {
        "light" => "light".to_string(),
        "dark" => "dark".to_string(),
        "system" => "system".to_string(),
        _ => default_theme(),
    };
    settings.theme_preset = match settings
        .theme_preset
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mist") => Some("mist".to_string()),
        Some("warm") => Some("warm".to_string()),
        Some("aurora") => Some("aurora".to_string()),
        Some("obsidian") => Some("obsidian".to_string()),
        Some("classic") => Some("classic".to_string()),
        Some("black-red") => Some("black-red".to_string()),
        _ => None,
    };
    settings.accent_color = match settings
        .accent_color
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("blue") => Some("blue".to_string()),
        Some("indigo") => Some("indigo".to_string()),
        Some("violet") => Some("violet".to_string()),
        Some("teal") => Some("teal".to_string()),
        Some("emerald") => Some("emerald".to_string()),
        Some("amber") => Some("amber".to_string()),
        _ => None,
    };
    if let Some(ref mut backdrop) = settings.chat_backdrop {
        normalize_chat_backdrop(backdrop);
    }
    normalize_black_red_selected_row_images(&mut settings.black_red_selected_row_images);
}

/// Random 8-character pairing key: no vowels and no look-alikes, so it can
/// be read out loud and typed on a phone without ambiguity.
pub fn generate_pair_key() -> String {
    const ALPHABET: &[u8] = b"23456789BCDFGHJKLMNPQRSTVWXZ";
    let mut out = String::with_capacity(8);
    for _ in 0..8 {
        out.push(ALPHABET[uuid::Uuid::new_v4().as_bytes()[0] as usize % ALPHABET.len()] as char);
    }
    out
}

fn default_models() -> HashMap<String, String> {
    HashMap::from([("claude".into(), "sonnet".into())])
}

fn default_system_proxy_enabled() -> bool {
    true
}

fn default_system_proxy_url() -> Option<String> {
    Some("http://127.0.0.1:7897".to_string())
}

fn default_claude_efforts() -> HashMap<String, String> {
    HashMap::from([("claude".into(), "xhigh".into())])
}

fn deserialize_default_models<'de, D: serde::Deserializer<'de>>(d: D) -> Result<HashMap<String, String>, D::Error> {
    let saved = HashMap::<String, String>::deserialize(d)?;
    let mut defaults = default_models();
    defaults.extend(saved);
    Ok(defaults)
}

fn deserialize_default_efforts<'de, D: serde::Deserializer<'de>>(d: D) -> Result<HashMap<String, String>, D::Error> {
    let saved = HashMap::<String, String>::deserialize(d)?;
    let mut defaults = default_claude_efforts();
    defaults.extend(saved);
    Ok(defaults)
}

impl Default for AppSettings {
    fn default() -> Self {
        let mut default_efforts = HashMap::new();
        // Claude defaults to xhigh; other engines retain medium.
        for engine in &[
            "claude", "pi", "omp", "agy", "codex", "grok", "opencode", "kimi", "dsh", "qoder",
            "qoder-cn", "cursor",
        ] {
            default_efforts.insert(engine.to_string(), "medium".to_string());
        }
        default_efforts.extend(default_claude_efforts());

        Self {
            theme: default_theme(),
            theme_preset: None,
            accent_color: None,
            chat_backdrop: None,
            black_red_selected_row_images: Vec::new(),
            titlebar: default_titlebar(),
            workspace_groups: Vec::new(),
            workspace_aliases: HashMap::new(),
            archived_workspaces: Vec::new(),
            workspace_denied_engines: HashMap::new(),
            enabled_builtin_agent_ids: Vec::new(),
            web_auth_enabled: false,
            web_auth_key: None,
            web_relay_url: None,
            web_relay_key: None,
            web_relay_on: None,
            web_relay_profile_protocol: None,
            language: default_language(),
            default_models: default_models(),
            custom_models: HashMap::new(),
            custom_model_labels: HashMap::new(),
            leader_allowed_models: HashMap::new(),
            leader_codex_service_tiers: HashMap::new(),
            leader_claude_account: None,
            default_efforts,
            default_claude_ultracode: false,
            omp_openai_service_tier: None,
            codex_service_tier: None,
            codex_home: None,
            codex_desktop_handoff_enabled: false,
            sidebar_thread_limit: default_sidebar_thread_limit(),
            sidebar_chat_list_mode: None,
            font_family: String::new(),
            font_file: String::new(),
            code_font_family: String::new(),
            code_font_file: String::new(),
            composer_send_shortcut: default_composer_send_shortcut(),
            new_session_shortcut: default_new_session_shortcut(),
            interrupt_shortcut: None,
            command_palette_shortcut: default_command_palette_shortcut(),
            sidebar_search_shortcut: default_sidebar_search_shortcut(),
            chat_search_shortcut: default_chat_search_shortcut(),
            toggle_terminal_shortcut: default_toggle_terminal_shortcut(),
            toggle_sidebar_shortcut: default_toggle_sidebar_shortcut(),
            toggle_side_panel_shortcut: default_toggle_side_panel_shortcut(),
            open_swarm_board_shortcut: default_open_swarm_board_shortcut(),
            save_file_shortcut: default_save_file_shortcut(),
            open_settings_shortcut: default_open_settings_shortcut(),
            increase_ui_scale_shortcut: default_increase_ui_scale_shortcut(),
            decrease_ui_scale_shortcut: default_decrease_ui_scale_shortcut(),
            reset_ui_scale_shortcut: default_reset_ui_scale_shortcut(),
            thinking_auto_collapse: None,
            beta_features: HashMap::new(),
            terminal_shell_path: None,
            dsh_host: None,
            dsh_port: None,
            dsh_auto_start: None,
            session_create_enabled: None,
            system_proxy_enabled: default_system_proxy_enabled(),
            system_proxy_url: default_system_proxy_url(),
            launch_proxy_protection_enabled: None,
            pet_enabled: false,
            pet_id: default_pet_id(),
            pet_scale: default_pet_scale(),
            pet_position: None,
            auto_title_enabled: None,
            auto_title_engine: None,
            auto_title_model: None,
            auto_title_effort: None,
            composer_prediction_model: None,
            bin_overrides: HashMap::new(),
        }
    }
}

impl AppSettings {
    pub fn bin_override(&self, engine: &str) -> Option<&str> {
        self.bin_overrides
            .get(&bin_override_key(engine))
            .and_then(Value::as_str)
    }
}

pub(crate) fn normalize_leader_claude_account(
    value: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(trimmed) = value.map(str::trim).filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    if trimmed == crate::config::LOCAL_PROVIDER_ID
        || trimmed
            .strip_prefix(crate::claude_profiles::PREFIX)
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    {
        return Ok(Some(trimmed.to_owned()));
    }
    Err("leaderClaudeAccount must be empty, __local_settings_json__, or a valid Claude account ID".into())
}

/// Keep exact model IDs (including aliases) and user order: the first entry is
/// the fallback when the app default is outside the policy. Reject an invalid
/// policy as a whole, so sanitizing it can never silently remove a restriction.
pub(crate) fn normalize_leader_allowed_models(
    policy: &HashMap<String, Option<Vec<String>>>,
) -> Result<HashMap<String, Option<Vec<String>>>, String> {
    let mut normalized = HashMap::new();
    for (engine, models) in policy {
        if !matches!(engine.as_str(), "claude" | "codex" | "agy" | "cursor") {
            return Err("leaderAllowedModels supports only claude, codex, agy and cursor engine keys".into());
        }
        let Some(models) = models else {
            normalized.insert(engine.clone(), None);
            continue;
        };
        if models.len() > 128 {
            return Err(format!("leaderAllowedModels.{engine} must contain at most 128 model IDs"));
        }
        let mut ids = Vec::new();
        for model in models {
            let id = model.trim();
            if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
                return Err(format!(
                    "leaderAllowedModels.{engine} model IDs must contain 1..256 UTF-8 bytes after trimming and no control characters"
                ));
            }
            if !ids.iter().any(|existing| existing == id) {
                ids.push(id.to_owned());
            }
        }
        normalized.insert(engine.clone(), Some(ids));
    }
    Ok(normalized)
}

/// Settings key for an engine's bin override: `{engine}Bin` in camelCase,
/// so hyphenated engine ids read the key the frontend actually writes
/// ("qoder-cn" → `qoderCnBin`, not `qoder-cnBin`).
fn bin_override_key(engine: &str) -> String {
    let mut key = String::with_capacity(engine.len() + 3);
    let mut uppercase_next = false;
    for ch in engine.chars() {
        if ch == '-' {
            uppercase_next = true;
        } else if std::mem::take(&mut uppercase_next) {
            key.extend(ch.to_uppercase());
        } else {
            key.push(ch);
        }
    }
    key.push_str("Bin");
    key
}

/// A bin override is a spawn target, so it must be a stable absolute path —
/// canonicalizable and outside temp dirs (a redirected /tmp path is the
/// classic local privilege-escalation plant).
pub(crate) fn validate_bin_override(value: &str) -> Result<std::path::PathBuf, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("empty path".to_string());
    }
    let path = std::path::PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err(format!("{trimmed}: not an absolute path"));
    }
    let canonical = std::fs::canonicalize(&path)
        .map_err(|e| format!("{}: cannot resolve ({e})", path.display()))?;
    reject_temp_root(&canonical, "binaries")?;
    Ok(canonical)
}

const TEMP_ROOTS: &[&str] = &[
    "/tmp",
    "/var/folders",
    "/private/tmp",
    "/private/var/folders",
];

fn reject_temp_root(path: &std::path::Path, kind: &str) -> Result<(), String> {
    for root in TEMP_ROOTS {
        if path.starts_with(root) {
            return Err(format!(
                "{}: {kind} under {root} are not allowed",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Codex home override: absolute directory (may not exist yet). `~` is
/// expanded. Same temp-dir refusal as bin overrides.
fn validate_home_override(value: &str) -> Result<std::path::PathBuf, String> {
    let expanded = crate::open_app::expand_user_path(value.trim())?;
    if !expanded.is_absolute() {
        return Err(format!("{}: not an absolute path", expanded.display()));
    }
    if expanded.exists() && !expanded.is_dir() {
        return Err(format!("{}: not a directory", expanded.display()));
    }
    let check = if expanded.exists() {
        std::fs::canonicalize(&expanded).unwrap_or_else(|_| expanded.clone())
    } else {
        expanded.clone()
    };
    reject_temp_root(&check, "homes")?;
    Ok(expanded)
}

/// Push `settings.codex_home` into this process's `CODEX_HOME` so every
/// existing `engine_home(Some("CODEX_HOME"), ".codex")` call site — official
/// config, history, skills, catalog probes, and spawned `codex` — sees the
/// same directory. Clearing the setting only unsets an env we previously
/// applied, so a launch-time `CODEX_HOME` survives.
pub(crate) fn apply_codex_home(settings: &AppSettings) {
    if crate::paths::is_dev_profile() { return; }
    static APPLIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if let Some(home) = settings
        .codex_home
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(expanded) = validate_home_override(home) {
            std::env::set_var("CODEX_HOME", expanded);
            APPLIED.store(true, std::sync::atomic::Ordering::Relaxed);
            return;
        }
    }
    if APPLIED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        std::env::remove_var("CODEX_HOME");
    }
}

pub fn read_settings() -> Result<AppSettings, String> {
    let path = crate::paths::settings_path();
    if !path.exists() {
        return Ok(AppSettings::default());
    }
    let content =
        std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if content.trim().is_empty() {
        return Ok(AppSettings::default());
    }
    let mut settings: AppSettings =
        serde_json::from_str(&content).map_err(|e| format!("parse {}: {e}", path.display()))?;
    remove_retired_connection_settings(&mut settings);
    normalize_pet_settings(&mut settings);
    normalize_sidebar_chat_list_mode(&mut settings);
    normalize_appearance_settings(&mut settings);
    crate::auto_title::config::normalize(&mut settings);
    if settings.launch_proxy_protection_enabled.is_none()
        && crate::launch_protection::resolve_launch_proxy_protection_enabled(&settings)
    {
        settings.launch_proxy_protection_enabled = Some(true);
        if let Ok(mut root) = serde_json::from_str::<Value>(&content) {
            if let Some(obj) = root.as_object_mut() {
                obj.insert("launchProxyProtectionEnabled".into(), Value::Bool(true));
                if let Ok(updated) = serde_json::to_string_pretty(&root) {
                    let _ = atomic_write(&path, &updated);
                }
            }
        }
    }
    Ok(settings)
}

/// Write-then-rename so a crash mid-write never leaves a truncated file that
/// the next read would reject as corrupt.
pub(crate) fn atomic_write(path: &std::path::Path, content: &str) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, content).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))
}

/// One-time import of the legacy app's sidebar groups. Group definitions
/// merge into our settings.json (matched by name; unseen legacy groups keep
/// their id and relative order, appended after existing entries), and each
/// already-imported workspace row picks up its legacy `settings.groupId`.
/// Assignments the user already made in the new app win (the `group_id IS
/// NULL` guard); any `workspaceGroupAssignments` written by interim builds is
/// absorbed into the workspaces table and the obsolete key stripped. Guarded
/// by a db meta flag; a fresh machine just records the flag.
pub fn import_legacy_groups_once(db: &crate::db::Db) -> Result<(), String> {
    {
        let conn = db.0.lock();
        let done = conn
            .query_row(
                "SELECT value FROM meta WHERE key='legacy_groups_import_v1'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok();
        if done.is_some() {
            return Ok(());
        }
    }
    {
        // Raw read-modify-write of settings.json: same write lock as every
        // other writer, so a concurrent persist cannot be overwritten.
        let _guard = settings_write_lock();
        import_legacy_groups_from(
            db,
            &crate::paths::settings_path(),
            &crate::paths::legacy_settings_path(),
            &crate::paths::legacy_workspaces_path(),
        )?;
    }
    let conn = db.0.lock();
    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES('legacy_groups_import_v1', '1')",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn import_legacy_groups_from(
    db: &crate::db::Db,
    settings_path: &std::path::Path,
    legacy_settings_path: &std::path::Path,
    legacy_workspaces_path: &std::path::Path,
) -> Result<(), String> {
    let conn = db.0.lock();
    // Raw JSON on our side: unrelated keys survive untouched and the obsolete
    // assignments key can be stripped precisely.
    let mut root: Value = match std::fs::read_to_string(settings_path) {
        Ok(content) if !content.trim().is_empty() => serde_json::from_str(&content)
            .map_err(|e| format!("parse {}: {e}", settings_path.display()))?,
        _ => Value::Object(serde_json::Map::new()),
    };
    if !root.is_object() {
        return Err(format!("{}: not a JSON object", settings_path.display()));
    }

    let legacy_groups: Vec<Value> = std::fs::read_to_string(legacy_settings_path)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .and_then(|v| v.get("workspaceGroups").and_then(Value::as_array).cloned())
        .unwrap_or_default();

    let mut groups: Vec<Value> = root
        .get("workspaceGroups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut next_sort = groups
        .iter()
        .filter_map(|g| g.get("sortOrder").and_then(Value::as_i64))
        .max()
        .map(|m| m + 1)
        .unwrap_or(0);
    // Legacy group id -> our group id; a name collision adopts the existing
    // group's id so legacy assignments still resolve.
    let mut id_map: HashMap<String, String> = HashMap::new();
    let mut changed = false;
    for legacy in &legacy_groups {
        let Some(name) = legacy
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.trim().is_empty())
        else {
            continue;
        };
        let legacy_id = legacy.get("id").and_then(Value::as_str).unwrap_or("");
        if let Some(existing) = groups
            .iter()
            .find(|g| g.get("name").and_then(Value::as_str) == Some(name))
        {
            if !legacy_id.is_empty() {
                if let Some(new_id) = existing.get("id").and_then(Value::as_str) {
                    id_map.insert(legacy_id.to_string(), new_id.to_string());
                }
            }
            continue;
        }
        let new_id = if legacy_id.is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            legacy_id.to_string()
        };
        if !legacy_id.is_empty() {
            id_map.insert(legacy_id.to_string(), new_id.clone());
        }
        groups.push(serde_json::json!({
            "id": new_id,
            "name": name,
            "sortOrder": next_sort,
            "copiesFolder": legacy.get("copiesFolder").cloned().unwrap_or(Value::Null),
        }));
        next_sort += 1;
        changed = true;
    }

    let valid_ids: std::collections::HashSet<String> = groups
        .iter()
        .filter_map(|g| g.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    // Interim builds stored assignments in settings.json; move them onto the
    // workspace rows (they reference workspace ids directly) and drop the key.
    let stale: Vec<(String, String)> = root
        .get("workspaceGroupAssignments")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(ws_id, gid)| {
                    gid.as_str()
                        .filter(|g| valid_ids.contains(*g))
                        .map(|g| (ws_id.clone(), g.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    if root
        .as_object_mut()
        .and_then(|m| m.remove("workspaceGroupAssignments"))
        .is_some()
    {
        changed = true;
    }

    // Legacy workspaces.json is a bare array; path is the join key because a
    // path conflict during the workspace import keeps the new-app row id.
    let legacy_assignments: Vec<(String, String)> = std::fs::read_to_string(legacy_workspaces_path)
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|w| {
            let path = w.get("path").and_then(Value::as_str)?.trim();
            let gid = w.pointer("/settings/groupId").and_then(Value::as_str)?;
            let new_gid = id_map
                .get(gid)
                .cloned()
                .or_else(|| valid_ids.contains(gid).then(|| gid.to_string()))?;
            (!path.is_empty()).then(|| (path.to_string(), new_gid))
        })
        .collect();

    if !groups.is_empty() || root.get("workspaceGroups").is_some() {
        root["workspaceGroups"] = Value::Array(groups);
    }
    if changed {
        let content = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
        atomic_write(settings_path, &content)?;
    }

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    // New-app explicit assignments first; legacy only fills what is still
    // ungrouped.
    for (ws_id, gid) in &stale {
        tx.execute(
            "UPDATE workspaces SET group_id=?2 WHERE id=?1 AND group_id IS NULL",
            rusqlite::params![ws_id, gid],
        )
        .map_err(|e| e.to_string())?;
    }
    for (path, gid) in &legacy_assignments {
        tx.execute(
            "UPDATE workspaces SET group_id=?2 WHERE path=?1 AND group_id IS NULL",
            rusqlite::params![path, gid],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

use tauri::Emitter;

#[tauri::command]
pub fn get_app_settings() -> Result<AppSettings, String> {
    read_settings()
}

#[tauri::command]
pub fn update_app_settings<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    mut settings: AppSettings,
) -> Result<(), String> {
    let prev_home = read_settings().ok().and_then(|s| s.codex_home);
    let warning = {
        let _guard = settings_write_lock();
        persist_settings_to(&mut settings, &crate::paths::settings_path())?
    };
    let result = warning.map_or(Ok(()), Err);
    // Other surfaces (the composer's proxy toggle) follow along without
    // re-reading settings.json.
    announce_settings(&app);
    // persist_settings reports committed-with-warnings as Err; the home change
    // is already on disk by then, so gate on the value, not on result.
    if prev_home != settings.codex_home {
        use tauri::Manager;
        if let Some(state) = app.try_state::<crate::AppState>() {
            crate::history::scanner::spawn_scan(
                std::sync::Arc::clone(&state.db),
                std::sync::Arc::clone(&state.sink),
            );
        }
    }
    result
}

/// Patch only Cursor's saved selection. Removal wins if an ID appears in both
/// lists; existing order is retained and new selections are appended in order.
fn merge_cursor_model_selection(
    settings: &mut AppSettings,
    add: Vec<String>,
    remove: Vec<String>,
) -> Result<Vec<String>, String> {
    let normalize = |models: Vec<String>| -> Result<Vec<String>, String> {
        let mut policy = normalize_leader_allowed_models(&HashMap::from([
            ("cursor".to_owned(), Some(models)),
        ]))?;
        Ok(policy.remove("cursor").flatten().unwrap_or_default())
    };
    let add = normalize(add)?;
    let remove = normalize(remove)?;
    if add.iter().chain(&remove).any(|id| {
        id.eq_ignore_ascii_case("auto") || id.eq_ignore_ascii_case("default")
    }) {
        return Err("Cursor model selections require concrete model IDs; auto/default are not allowed".into());
    }
    let mut selected = normalize(settings.leader_allowed_models.get("cursor")
        .cloned().flatten().unwrap_or_default())?;
    // Legacy settings could contain automatic aliases, which never authorize
    // a concrete Cursor model and are also excluded by the settings UI.
    selected.retain(|id| !id.eq_ignore_ascii_case("auto")
        && !id.eq_ignore_ascii_case("default") && !remove.contains(id));
    for id in add {
        if !remove.contains(&id) && !selected.contains(&id) {
            selected.push(id);
        }
    }
    let selected = normalize(selected)?;
    settings.leader_allowed_models.insert("cursor".into(), Some(selected.clone()));
    Ok(selected)
}

#[tauri::command]
pub fn update_cursor_model_selection<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    add: Vec<String>,
    remove: Vec<String>,
) -> Result<Vec<String>, String> {
    let (selected, warning) = {
        let _guard = settings_write_lock();
        let mut settings = read_settings()?;
        let selected = merge_cursor_model_selection(&mut settings, add, remove)?;
        let warning = persist_settings_committed(&mut settings)?;
        (selected, warning)
    };
    // Sanitized settings may have committed even when persistence reports a warning.
    announce_settings(&app);
    warning.map_or(Ok(selected), Err)
}

fn remove_retired_connection_settings(settings: &mut AppSettings) {
    // Flattened extension fields must not keep retired controls alive.
    settings.bin_overrides.remove("spellcastConnectionEnabled");
    settings.bin_overrides.remove("spellcastConnectionGeneration");
    settings.bin_overrides.remove("agyAutoCompactOverrideEnabled");
    settings.bin_overrides.remove("agyAutoCompactOverride");
}

/// Validate + persist + apply. The public command keeps reporting rejected
/// fields as an error, even though the sanitized snapshot was committed.
pub fn persist_settings(settings: &mut AppSettings) -> Result<(), String> {
    let _guard = settings_write_lock();
    match persist_settings_committed(settings)? {
        Some(warning) => Err(warning),
        None => Ok(()),
    }
}

/// Persist a settings snapshot while distinguishing failures before the
/// atomic write from warnings produced after the sanitized snapshot commits.
///
/// Callers doing a read→modify→write must hold [`settings_write_lock`]
/// across the whole cycle; this function only performs the write half.
pub(crate) fn persist_settings_committed(
    settings: &mut AppSettings,
) -> Result<Option<String>, String> {
    let path = crate::paths::settings_path();
    persist_settings_to(settings, &path)
}

fn persist_settings_to(
    settings: &mut AppSettings,
    path: &std::path::Path,
) -> Result<Option<String>, String> {
    let leader_allowed_models = normalize_leader_allowed_models(&settings.leader_allowed_models)?;
    if settings.leader_codex_service_tiers.values().any(|tier| !matches!(tier.as_str(), "priority" | "ultrafast")) {
        return Err("leaderCodexServiceTiers must contain only priority or ultrafast values".into());
    }
    let allowed_codex_models = leader_allowed_models.get("codex").and_then(Option::as_ref);
    settings.leader_codex_service_tiers.retain(|model, _| {
        allowed_codex_models.is_some_and(|models| models.contains(model))
    });
    settings.leader_allowed_models = leader_allowed_models;
    settings.leader_claude_account =
        normalize_leader_claude_account(settings.leader_claude_account.as_deref())?;
    settings.workspace_denied_engines =
        crate::workspace_engine_access::normalize_map(&settings.workspace_denied_engines);
    remove_retired_connection_settings(settings);
    normalize_pet_settings(settings);
    normalize_sidebar_chat_list_mode(settings);
    normalize_appearance_settings(settings);
    crate::auto_title::config::normalize(settings);
    settings.composer_prediction_model = crate::composer_prediction::configured_prediction_model(
        settings.composer_prediction_model.as_deref(),
    )?;
    if settings.launch_proxy_protection_enabled.is_none()
        && crate::launch_protection::resolve_launch_proxy_protection_enabled(settings)
    {
        settings.launch_proxy_protection_enabled = Some(true);
    }
    if settings
        .omp_openai_service_tier
        .as_deref()
        .is_some_and(|tier| !matches!(tier, "default" | "priority"))
    {
        return Err("Invalid OMP OpenAI service tier".to_string());
    }
    if settings
        .codex_service_tier
        .as_deref()
        .is_some_and(|tier| !crate::engine::valid_codex_service_tier(tier))
    {
        return Err("Invalid Codex service tier".to_string());
    }
    if settings.web_auth_enabled && settings.web_auth_key.is_none() {
        settings.web_auth_key = Some(generate_pair_key());
    } else if !settings.web_auth_enabled {
        settings.web_auth_key = None;
    }
    // Reject only the offending bin-override fields: the rest of the settings
    // still persist, and the warning names what was dropped.
    let mut rejected = Vec::new();
    settings.bin_overrides.retain(|key, value| {
        let Some(text) = value.as_str() else {
            return true; // non-string extras round-trip untouched
        };
        if !key.ends_with("Bin") || text.trim().is_empty() {
            return true;
        }
        match validate_bin_override(text) {
            Ok(_) => true,
            Err(reason) => {
                rejected.push(format!("{key}: {reason}"));
                false
            }
        }
    });
    // Same spawn-target validation as bin overrides; an invalid shell path is
    // dropped so a typo can never wedge every terminal spawn.
    if let Some(shell) = settings.terminal_shell_path.take() {
        let trimmed = shell.trim().to_string();
        if !trimmed.is_empty() {
            match validate_bin_override(&trimmed) {
                Ok(_) => settings.terminal_shell_path = Some(trimmed),
                Err(reason) => rejected.push(format!("terminalShellPath: {reason}")),
            }
        }
    }
    if let Some(home) = settings.codex_home.take() {
        let trimmed = home.trim().to_string();
        if !trimmed.is_empty() {
            match validate_home_override(&trimmed) {
                Ok(path) => settings.codex_home = Some(path.to_string_lossy().into_owned()),
                Err(reason) => rejected.push(format!("codexHome: {reason}")),
            }
        }
    }
    let content = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    // Reject before persisting: an invalid proxy URL must not be saved (the
    // frontend rolls its drafts back on this error).
    crate::proxy::validate_proxy_settings(&settings)?;
    atomic_write(path, &content)?;

    let mut warnings = Vec::new();
    if !rejected.is_empty() {
        warnings.push(format!("rejected settings: {}", rejected.join("; ")));
    }
    // The snapshot is already durable here. Keep any future apply failure in
    // the committed-warning channel rather than misreporting it as a rollback.
    if let Err(error) = crate::proxy::apply_app_proxy_settings(&settings) {
        warnings.push(error);
    }
    // Infallible: an invalid home was already rejected above, and a stale
    // value simply leaves CODEX_HOME untouched.
    apply_codex_home(settings);
    Ok((!warnings.is_empty()).then(|| warnings.join("; ")))
}

/// A submitted pairing key is accepted only when one is configured and the two
/// match, case-insensitively (the caller normalises the form field). The cases
/// that must never pass — no key configured, an empty submission, the
/// `--------` the UI shows while authorization is off — are pinned by a test.
pub(crate) fn pairing_key_matches(expected: &str, submitted: &str) -> bool {
    !expected.is_empty() && !submitted.is_empty() && submitted.eq_ignore_ascii_case(expected)
}

/// Serialises every read-modify-write of settings.json. Without it two
/// writers — a timed key rotation and a relay-switch persist, say — can each
/// read the other's pre-write snapshot and the later write silently drops the
/// earlier one's field. It also keeps the pairing key's compare-and-rotate
/// atomic: two devices posting the same code must not both be admitted.
static SETTINGS_WRITE_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Hold across a full read→modify→persist of settings.json.
pub(crate) fn settings_write_lock() -> parking_lot::MutexGuard<'static, ()> {
    SETTINGS_WRITE_LOCK.lock()
}

/// Spend the pairing key on one device: rotates `settings` in place and
/// answers whether the browser may be admitted. Pure, so the property that
/// matters — a code opens exactly one pairing — is pinned by a test without a
/// running app; `consume_web_auth_key` adds the lock and the disk round-trip.
fn spend_pair_key(settings: &mut AppSettings, submitted: &str) -> bool {
    if !settings.web_auth_enabled {
        return false;
    }
    if !pairing_key_matches(
        settings.web_auth_key.as_deref().unwrap_or_default(),
        submitted,
    ) {
        return false;
    }
    settings.web_auth_key = Some(generate_pair_key());
    true
}

/// Spend the pairing key on one device: compare and rotate under a single
/// lock, so a code is good for exactly one pairing. `false` means the browser
/// must not be admitted — wrong key, or the switch is off and there is nothing
/// to pair with.
pub fn consume_web_auth_key(app: &tauri::AppHandle, submitted: &str) -> Result<bool, String> {
    let _guard = settings_write_lock();
    let mut settings = read_settings()?;
    if !spend_pair_key(&mut settings, submitted) {
        return Ok(false);
    }
    let warning = persist_settings_committed(&mut settings)?;
    announce_settings(app);
    if let Some(warning) = warning {
        eprintln!("[settings] pairing key committed with warning: {warning}");
    }
    Ok(true)
}

/// Rotate the pairing key (only when the switch is on) and tell every surface
/// that settings moved. Used on a timer and by the 换一个 button, so a code
/// never lingers even when nobody pairs with it.
pub fn rotate_web_auth_key(app: &tauri::AppHandle) -> Result<(), String> {
    let _guard = settings_write_lock();
    let mut settings = read_settings()?;
    if !settings.web_auth_enabled {
        return Ok(());
    }
    settings.web_auth_key = Some(generate_pair_key());
    let warning = persist_settings_committed(&mut settings)?;
    announce_settings(app);
    if let Some(warning) = warning {
        eprintln!("[settings] pairing key rotation committed with warning: {warning}");
    }
    Ok(())
}

/// Through the sink: the webview *and* every browser attached over the bridge
/// must see the new code, or a phone would keep showing one that is spent.
pub(crate) fn announce_settings<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use crate::event_sink::Emit;
    use tauri::Manager;
    if let Some(state) = app.try_state::<crate::AppState>() {
        state.emitters.emit_json("settings://changed", "null");
    } else {
        let _ = app.emit("settings://changed", ());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_selection_patch_merges_in_order_and_removal_wins() {
        let mut settings: AppSettings = serde_json::from_value(serde_json::json!({
            "theme":"dark", "defaultModels":{"cursor":"other"},
            "leaderAllowedModels":{"cursor":["first","second"],"claude":["sonnet"],"codex":null}
        })).unwrap();
        let selected = merge_cursor_model_selection(&mut settings,
            vec![" second ".into(), "third".into(), "first".into(), "third".into()],
            vec!["first".into()]).unwrap();
        assert_eq!(selected, ["second", "third"]);
        assert_eq!(settings.theme, "dark");
        assert_eq!(settings.default_models["cursor"], "other");
        assert_eq!(settings.leader_allowed_models["claude"], Some(vec!["sonnet".into()]));
        assert_eq!(settings.leader_allowed_models["codex"], None);
        assert!(crate::engine::cursor::ensure_model_selected(&settings, Some("third")).is_ok());
        assert!(crate::engine::cursor::ensure_model_selected(&settings, Some("first")).is_err());
    }

    #[test]
    fn cursor_selection_patch_rejects_invalid_inputs_without_mutation() {
        let mut settings: AppSettings = serde_json::from_value(serde_json::json!({
            "leaderAllowedModels":{"cursor":["saved"]}
        })).unwrap();
        let original = settings.leader_allowed_models.clone();
        for invalid in [vec!["auto".into()], vec![" DEFAULT ".into()], vec![" ".into()],
            vec!["bad\nmodel".into()], vec!["x".repeat(257)], vec!["model".into();129]] {
            assert!(merge_cursor_model_selection(&mut settings, invalid.clone(), vec![]).is_err());
            assert!(merge_cursor_model_selection(&mut settings, vec![], invalid).is_err());
            assert_eq!(settings.leader_allowed_models, original);
        }
        settings.leader_allowed_models.insert("cursor".into(),
            Some((0..128).map(|index| format!("model-{index}")).collect()));
        let original = settings.leader_allowed_models.clone();
        assert!(merge_cursor_model_selection(&mut settings, vec!["overflow".into()], vec![]).is_err());
        assert_eq!(settings.leader_allowed_models, original);
    }

    #[test]
    fn cursor_selection_patch_cleans_legacy_automatic_aliases() {
        let mut settings: AppSettings = serde_json::from_value(serde_json::json!({
            "leaderAllowedModels":{"cursor":[" AUTO ","first","default","second","Auto"],"claude":["auto"]}
        })).unwrap();
        let selected = merge_cursor_model_selection(&mut settings, vec!["third".into()], vec![]).unwrap();
        assert_eq!(selected, ["first", "second", "third"]);
        assert_eq!(settings.leader_allowed_models["claude"], Some(vec!["auto".into()]));
        assert!(crate::engine::cursor::ensure_model_selected(&settings, Some("first")).is_ok());
        assert!(crate::engine::cursor::ensure_model_selected(&settings, Some("auto")).is_err());
    }

    #[test]
    fn cursor_selection_patch_persists_and_preserves_other_settings_on_next_patch() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let mut settings: AppSettings = serde_json::from_value(serde_json::json!({
            "theme":"dark", "leaderAllowedModels":{"claude":["sonnet"],"agy":[]},
            "defaultModels":{"cursor":"unselected"}
        })).unwrap();
        merge_cursor_model_selection(&mut settings, vec!["first".into()], vec![]).unwrap();
        persist_settings_to(&mut settings, &path).unwrap();
        let mut latest: AppSettings = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        merge_cursor_model_selection(&mut latest, vec!["second".into()], vec!["first".into()]).unwrap();
        persist_settings_to(&mut latest, &path).unwrap();
        let saved: AppSettings = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.leader_allowed_models["cursor"], Some(vec!["second".into()]));
        assert_eq!(saved.leader_allowed_models["claude"], Some(vec!["sonnet".into()]));
        assert_eq!(saved.leader_allowed_models["agy"], Some(vec![]));
        assert_eq!(saved.theme, "dark");
        assert_eq!(saved.default_models["cursor"], "unselected");
        assert!(crate::engine::cursor::ensure_model_selected(&saved, Some("second\u{1e}{\"context\":\"500k\"}")).is_ok());
        assert!(crate::engine::cursor::ensure_model_selected(&saved, Some("first")).is_err());
        assert!(crate::engine::cursor::ensure_model_selected(&saved, Some("unselected")).is_err());
    }

    #[test]
    fn claude_defaults_fill_missing_preferences_without_overwriting_saved_choices() {
        let fresh = AppSettings::default();
        assert_eq!(fresh.default_models["claude"], "sonnet");
        assert_eq!(fresh.default_efforts["claude"], "xhigh");
        assert_eq!(fresh.default_efforts["codex"], "medium");
        for raw in [
            serde_json::json!({}),
            serde_json::json!({"defaultModels": {}, "defaultEfforts": {}}),
            serde_json::json!({"defaultModels": {"codex": "saved"}, "defaultEfforts": {"codex": "high"}}),
        ] {
            let settings: AppSettings = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(settings.default_models["claude"], "sonnet");
            assert_eq!(settings.default_efforts["claude"], "xhigh");
            if raw["defaultModels"]["codex"].is_string() {
                assert_eq!(settings.default_models["codex"], "saved");
                assert_eq!(settings.default_efforts["codex"], "high");
            }
        }
        for (model, effort) in [("opus", "low"), ("default", "medium"), ("", "")] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "defaultModels": {"claude": model}, "defaultEfforts": {"claude": effort}
            })).unwrap();
            let reopened: AppSettings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
            assert_eq!(reopened.default_models["claude"], model);
            assert_eq!(reopened.default_efforts["claude"], effort);
        }
    }

    #[test]
    fn leader_model_policy_legacy_deserialization_and_round_trip() {
        let legacy: AppSettings = serde_json::from_value(serde_json::json!({"theme":"dark"})).unwrap();
        assert!(legacy.leader_allowed_models.is_empty());
        assert!(AppSettings::default().leader_allowed_models.is_empty());
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "leaderAllowedModels":{"claude":["sonnet","sonnet[1m]"],"codex":[],"agy":null}
        })).unwrap();
        let serialized = serde_json::to_value(&settings).unwrap();
        assert_eq!(serialized["leaderAllowedModels"], serde_json::json!({"claude":["sonnet","sonnet[1m]"],"codex":[],"agy":null}));
        assert!(!settings.leader_allowed_models.contains_key("cursor"));
        assert_eq!(settings.leader_allowed_models.get("agy"), Some(&None));
        assert_eq!(normalize_leader_allowed_models(&settings.leader_allowed_models).unwrap(), settings.leader_allowed_models);
        let restored: AppSettings = serde_json::from_value(serialized).unwrap();
        assert_eq!(restored.leader_allowed_models, settings.leader_allowed_models);
    }

    #[test]
    fn leader_codex_speed_settings_round_trip_only_selected_models() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let legacy: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(legacy.leader_codex_service_tiers.is_empty());
        let mut settings: AppSettings = serde_json::from_value(serde_json::json!({
            "leaderAllowedModels": {"codex": ["gpt-6.2-sol", "gpt-6.2-astra"]},
            "leaderCodexServiceTiers": {"gpt-6.2-sol": "ultrafast", "gpt-6.2-astra": "priority", "removed": "priority"}
        })).unwrap();
        persist_settings_to(&mut settings, &path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let restored: AppSettings = serde_json::from_str(&written).unwrap();
        assert_eq!(restored.leader_codex_service_tiers, HashMap::from([
            ("gpt-6.2-sol".into(), "ultrafast".into()),
            ("gpt-6.2-astra".into(), "priority".into()),
        ]));
        settings.leader_codex_service_tiers.insert("gpt-6.2-sol".into(), "unknown".into());
        assert!(persist_settings_to(&mut settings, &path).unwrap_err().contains("leaderCodexServiceTiers"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), written);
        settings.leader_codex_service_tiers = restored.leader_codex_service_tiers;
        settings.leader_allowed_models.insert("codex".into(), None);
        persist_settings_to(&mut settings, &path).unwrap();
        assert!(settings.leader_codex_service_tiers.is_empty());
    }

    #[test]
    fn leader_model_policy_normalizes_exact_ids_preserving_fallback_order() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "leaderAllowedModels":{"claude":[" opus ","sonnet[1m]","opus","Sonnet","提供商/model","\u{feff}sonnet","sonnet\u{0085}"],"codex":[]}
        })).unwrap();
        let normalized = normalize_leader_allowed_models(&settings.leader_allowed_models).unwrap();
        assert_eq!(normalized["claude"].as_ref().unwrap(), &["opus","sonnet[1m]","Sonnet","提供商/model","\u{feff}sonnet","sonnet"]);
        assert!(normalized["codex"].as_ref().unwrap().is_empty());
        assert_eq!(normalize_leader_allowed_models(&normalized).unwrap(), normalized);
    }

    #[test]
    fn leader_model_policy_rejects_invalid_keys_entries_and_bounds_before_write() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        std::fs::write(&path, "existing settings").unwrap();
        let cases = [
            serde_json::json!({"pi":["model"]}),
            serde_json::json!({"Claude":["sonnet"]}),
            serde_json::json!({"claude":[""]}),
            serde_json::json!({"codex":["valid","  "]}),
            serde_json::json!({"claude":["invalid\nmodel"]}),
            serde_json::json!({"codex":["bad\u{0000}id"]}),
            serde_json::json!({"codex":["a".repeat(257)]}),
            serde_json::json!({"claude":["模".repeat(86)]}),
            serde_json::json!({"codex":vec!["model";129]}),
        ];
        for policy in cases {
            let mut settings: AppSettings = serde_json::from_value(serde_json::json!({"leaderAllowedModels":policy})).unwrap();
            let original = settings.leader_allowed_models.clone();
            assert!(persist_settings_to(&mut settings, &path).unwrap_err().contains("leaderAllowedModels"));
            assert_eq!(settings.leader_allowed_models, original, "invalid policy cannot be partly sanitized");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "existing settings");
        }
        let boundary = HashMap::from([("codex".into(), Some(vec!["x".repeat(256);128]))]);
        assert_eq!(normalize_leader_allowed_models(&boundary).unwrap()["codex"].as_ref().unwrap().len(), 1);
    }

    #[test]
    fn claude_ultracode_default_is_false_and_both_values_round_trip() {
        assert!(!AppSettings::default().default_claude_ultracode);
        let old: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!old.default_claude_ultracode);
        for enabled in [false, true] {
            let settings: AppSettings = serde_json::from_value(
                serde_json::json!({"defaultClaudeUltracode":enabled}),
            ).unwrap();
            assert_eq!(settings.default_claude_ultracode, enabled);
            assert_eq!(serde_json::to_value(&settings).unwrap()["defaultClaudeUltracode"], enabled);
        }
    }

    #[test]
    fn retired_connection_fields_are_removed_without_losing_unrelated_settings() {
        for retired_value in [serde_json::json!(false), serde_json::json!(true), serde_json::json!("off")] {
            let raw = serde_json::json!({
                "theme": "light",
                "spellcastConnectionEnabled": retired_value,
                "spellcastConnectionGeneration": "old-generation",
                "futurePreference": {"keep": true}
            });
            let mut settings: AppSettings = serde_json::from_value(raw).unwrap();
            remove_retired_connection_settings(&mut settings);
            let normalized = serde_json::to_value(&settings).unwrap();
            assert!(normalized.get("spellcastConnectionEnabled").is_none());
            assert!(normalized.get("spellcastConnectionGeneration").is_none());
            assert_eq!(normalized["futurePreference"], serde_json::json!({"keep": true}));
            // The write path also sanitizes snapshots submitted by an older client.
            settings.bin_overrides.insert("spellcastConnectionEnabled".into(), retired_value);
            settings.bin_overrides.insert("spellcastConnectionGeneration".into(), serde_json::json!("resubmitted"));
            let scratch = Scratch::new();
            let path = scratch.path("settings.json");
            persist_settings_to(&mut settings, &path).unwrap();
            let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert!(saved.get("spellcastConnectionEnabled").is_none());
            assert!(saved.get("spellcastConnectionGeneration").is_none());
            assert_eq!(saved["theme"], "light");
            assert_eq!(saved["futurePreference"], serde_json::json!({"keep": true}));
        }
    }

    #[test]
    fn retired_agy_context_overrides_are_dropped_on_read_and_write() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let raw = serde_json::json!({
            "agyAutoCompactOverrideEnabled": true,
            "agyAutoCompactOverride": "500000",
            "futurePreference": {"keep": true}
        });
        let mut settings: AppSettings = serde_json::from_value(raw).unwrap();
        remove_retired_connection_settings(&mut settings);
        let normalized = serde_json::to_value(&settings).unwrap();
        assert!(normalized.get("agyAutoCompactOverrideEnabled").is_none());
        assert!(normalized.get("agyAutoCompactOverride").is_none());
        // Older clients may submit these fields again through generic settings.
        settings.bin_overrides.insert("agyAutoCompactOverrideEnabled".into(), serde_json::json!(true));
        settings.bin_overrides.insert("agyAutoCompactOverride".into(), serde_json::json!("80%"));
        persist_settings_to(&mut settings, &path).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(saved.get("agyAutoCompactOverrideEnabled").is_none());
        assert!(saved.get("agyAutoCompactOverride").is_none());
        assert_eq!(saved["futurePreference"], serde_json::json!({"keep": true}));
    }

    #[test]
    fn composer_prediction_model_defaults_to_follow_and_round_trips_independently() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let legacy: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(legacy.composer_prediction_model.is_none());
        for selected in [Some(" prediction-model "), None, Some(" ")] {
            let mut settings = AppSettings {
                composer_prediction_model: selected.map(str::to_string),
                auto_title_model: Some("opus".into()),
                default_models: HashMap::from([("codex".into(), "chat-model".into())]),
                ..Default::default()
            };
            persist_settings_to(&mut settings, &path).unwrap();
            let reopened: AppSettings = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let expected = selected.filter(|model| !model.trim().is_empty()).map(str::trim);
            assert_eq!(reopened.composer_prediction_model.as_deref(), expected);
            assert_eq!(reopened.auto_title_model.as_deref(), Some("opus"));
            assert_eq!(reopened.default_models["codex"], "chat-model");
        }
        let malformed: AppSettings = serde_json::from_value(serde_json::json!({
            "composerPredictionModel": {"bad": true}, "theme": "dark"
        })).unwrap();
        assert!(malformed.composer_prediction_model.is_none());
        assert_eq!(malformed.theme, "dark");
    }

    #[test]
    fn invalid_composer_prediction_model_does_not_overwrite_saved_settings() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let mut settings = AppSettings { composer_prediction_model: Some("saved-model".into()), ..Default::default() };
        persist_settings_to(&mut settings, &path).unwrap();
        settings.composer_prediction_model = Some("bad model".into());
        assert!(persist_settings_to(&mut settings, &path).is_err());
        let reopened: AppSettings = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(reopened.composer_prediction_model.as_deref(), Some("saved-model"));
    }

    #[test]
    fn codex_desktop_handoff_defaults_off_and_persists_explicit_choice() {
        assert!(!AppSettings::default().codex_desktop_handoff_enabled);
        let legacy: AppSettings = serde_json::from_value(serde_json::json!({"theme":"dark"})).unwrap();
        assert!(!legacy.codex_desktop_handoff_enabled);
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        for enabled in [true, false] {
            let mut settings = AppSettings {
                codex_desktop_handoff_enabled: enabled,
                auto_title_model: Some("haiku".into()),
                auto_title_effort: Some("low".into()),
                bin_overrides: HashMap::from([("futurePreference".into(), serde_json::json!({"keep":true}))]),
                ..Default::default()
            };
            assert_eq!(persist_settings_to(&mut settings, &path).unwrap(), None);
            let saved = std::fs::read_to_string(&path).unwrap();
            let json: serde_json::Value = serde_json::from_str(&saved).unwrap();
            assert_eq!(json["codexDesktopHandoffEnabled"], enabled);
            let reopened: AppSettings = serde_json::from_str(&saved).unwrap();
            assert_eq!(reopened.codex_desktop_handoff_enabled, enabled);
            assert_eq!(reopened.auto_title_model.as_deref(), Some("haiku"));
            assert_eq!(reopened.bin_overrides["futurePreference"], serde_json::json!({"keep":true}));
        }
    }

    #[test]
    fn bin_override_key_camel_cases_hyphenated_engine_ids() {
        assert_eq!(bin_override_key("claude"), "claudeBin");
        assert_eq!(bin_override_key("qoder"), "qoderBin");
        assert_eq!(bin_override_key("qoder-cn"), "qoderCnBin");
    }

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir()
                .join(format!("ccgui-next-settings-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self, name: &str) -> std::path::PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn insert_workspace(db: &crate::db::Db, id: &str, path: &str) {
        let conn = db.0.lock();
        conn.execute(
            "INSERT INTO workspaces(id, path, name) VALUES(?1, ?2, ?3)",
            rusqlite::params![id, path, path.rsplit('/').next().unwrap_or(path)],
        )
        .unwrap();
    }

    fn group_of(db: &crate::db::Db, id: &str) -> Option<String> {
        let conn = db.0.lock();
        conn.query_row(
            "SELECT group_id FROM workspaces WHERE id=?1",
            rusqlite::params![id],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// Mirrors the real upgrade: the new app already has one user-made group
    /// with a stale settings-map assignment, the legacy app has three groups
    /// and per-workspace `settings.groupId` rows.
    #[test]
    fn legacy_group_import_merges_and_assigns() {
        let scratch = Scratch::new();
        let db = crate::db::Db::open_at(&scratch.path("app.db")).unwrap();
        insert_workspace(&db, "ws-new", "/repos/desktop-cc-gui");
        insert_workspace(&db, "ws-jb", "/repos/jetbrains-cc-gui");
        insert_workspace(&db, "ws-free", "/repos/sub2api");

        std::fs::write(
            scratch.path("settings.json"),
            r#"{
                "theme": "system",
                "workspaceGroups": [{"id": "g-new", "name": "测试", "sortOrder": 0}],
                "workspaceGroupAssignments": {"ws-new": "g-new"},
                "claudeBin": null
            }"#,
        )
        .unwrap();
        std::fs::write(
            scratch.path("legacy-settings.json"),
            r#"{
                "workspaceGroups": [
                    {"id": "g-oss", "name": "开源项目", "sortOrder": 0, "copiesFolder": null},
                    {"id": "g-relay", "name": "中转站项目", "sortOrder": 1, "copiesFolder": "/copies"},
                    {"id": "g-knowledge", "name": "知识项目", "sortOrder": 2, "copiesFolder": null}
                ]
            }"#,
        )
        .unwrap();
        std::fs::write(
            scratch.path("legacy-workspaces.json"),
            r#"[
                {"path": "/repos/desktop-cc-gui", "settings": {"groupId": "g-oss"}},
                {"path": "/repos/jetbrains-cc-gui", "settings": {"groupId": "g-oss"}},
                {"path": "/repos/sub2api", "settings": {"groupId": "g-relay"}},
                {"path": "/repos/unknown", "settings": {"groupId": "g-dangling"}}
            ]"#,
        )
        .unwrap();

        import_legacy_groups_from(
            &db,
            &scratch.path("settings.json"),
            &scratch.path("legacy-settings.json"),
            &scratch.path("legacy-workspaces.json"),
        )
        .unwrap();

        let merged: Value =
            serde_json::from_str(&std::fs::read_to_string(scratch.path("settings.json")).unwrap())
                .unwrap();
        // Obsolete key stripped, unrelated keys preserved.
        assert!(merged.get("workspaceGroupAssignments").is_none());
        assert_eq!(merged.get("theme").and_then(Value::as_str), Some("system"));
        assert!(merged.get("claudeBin").is_some());
        let groups = merged
            .get("workspaceGroups")
            .and_then(Value::as_array)
            .unwrap();
        // Existing group untouched; legacy groups appended in legacy order,
        // keeping their ids and copiesFolder.
        assert_eq!(groups.len(), 4);
        assert_eq!(groups[0]["id"], "g-new");
        assert_eq!(groups[0]["sortOrder"], 0);
        assert_eq!(groups[1]["id"], "g-oss");
        assert_eq!(groups[1]["sortOrder"], 1);
        assert_eq!(groups[2]["id"], "g-relay");
        assert_eq!(groups[2]["copiesFolder"], "/copies");
        assert_eq!(groups[3]["id"], "g-knowledge");

        // The explicit new-app assignment wins over the legacy one; legacy
        // fills the rest; dangling group ids are skipped.
        assert_eq!(group_of(&db, "ws-new").as_deref(), Some("g-new"));
        assert_eq!(group_of(&db, "ws-jb").as_deref(), Some("g-oss"));
        assert_eq!(group_of(&db, "ws-free").as_deref(), Some("g-relay"));
    }

    /// A name collision adopts the existing group, and legacy assignments to
    /// it still resolve.
    #[test]
    fn legacy_group_import_dedupes_by_name() {
        let scratch = Scratch::new();
        let db = crate::db::Db::open_at(&scratch.path("app.db")).unwrap();
        insert_workspace(&db, "ws-1", "/repos/a");
        std::fs::write(
            scratch.path("settings.json"),
            r#"{"workspaceGroups": [{"id": "g-existing", "name": "开源项目", "sortOrder": 0}]}"#,
        )
        .unwrap();
        std::fs::write(
            scratch.path("legacy-settings.json"),
            r#"{"workspaceGroups": [{"id": "g-legacy", "name": "开源项目", "sortOrder": 0}]}"#,
        )
        .unwrap();
        std::fs::write(
            scratch.path("legacy-workspaces.json"),
            r#"[{"path": "/repos/a", "settings": {"groupId": "g-legacy"}}]"#,
        )
        .unwrap();

        import_legacy_groups_from(
            &db,
            &scratch.path("settings.json"),
            &scratch.path("legacy-settings.json"),
            &scratch.path("legacy-workspaces.json"),
        )
        .unwrap();

        let merged: Value =
            serde_json::from_str(&std::fs::read_to_string(scratch.path("settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            merged
                .get("workspaceGroups")
                .and_then(Value::as_array)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(group_of(&db, "ws-1").as_deref(), Some("g-existing"));
    }

    /// Fresh machine: no legacy files, no settings file — nothing is created.
    #[test]
    fn legacy_group_import_noop_without_legacy() {
        let scratch = Scratch::new();
        let db = crate::db::Db::open_at(&scratch.path("app.db")).unwrap();
        import_legacy_groups_from(
            &db,
            &scratch.path("settings.json"),
            &scratch.path("missing-settings.json"),
            &scratch.path("missing-workspaces.json"),
        )
        .unwrap();
        assert!(!scratch.path("settings.json").exists());
    }

    #[test]
    fn naming_picks_persist_and_reopen_without_enabling_or_changing_chat() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        for (model, effort, expected_model, expected_effort) in [
            ("opus", "xhigh", "opus", "xhigh"),
            ("haiku", "max", "haiku", "max"),
            ("sonnet", "ultra", "sonnet", "max"),
            ("bad", "bad", "sonnet", "xhigh"),
        ] {
            let mut settings = AppSettings {
                auto_title_enabled: Some(false),
                auto_title_model: Some(model.into()),
                auto_title_effort: Some(effort.into()),
                default_models: HashMap::from([("claude".into(), "haiku".into())]),
                default_efforts: HashMap::from([("claude".into(), "medium".into())]),
                ..Default::default()
            };
            assert_eq!(persist_settings_to(&mut settings, &path).unwrap(), None);
            let reopened: AppSettings = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(reopened.auto_title_model.as_deref(), Some(expected_model));
            assert_eq!(reopened.auto_title_effort.as_deref(), Some(expected_effort));
            assert_eq!(reopened.auto_title_enabled, Some(false));
            assert_eq!(reopened.default_models["claude"], "haiku");
            assert_eq!(reopened.default_efforts["claude"], "medium");
        }
    }

    #[test]
    fn committed_settings_warning_is_distinct_from_precommit_failure() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let missing_bin = scratch.path("missing-claude");
        let mut settings = AppSettings {
            web_relay_on: Some(true),
            web_relay_url: Some("https://relay.example".to_string()),
            web_relay_key: Some("SAVED_KEY".to_string()),
            ..AppSettings::default()
        };
        settings.bin_overrides.insert(
            "claudeBin".to_string(),
            Value::String(missing_bin.to_string_lossy().into_owned()),
        );

        let warning = persist_settings_to(&mut settings, &path)
            .expect("a rejected binary is a committed warning")
            .expect("the rejected field is reported");
        assert!(warning.contains("claudeBin"));
        let saved: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(!saved.bin_overrides.contains_key("claudeBin"));
        assert_eq!(
            crate::relay::autostart_target(&saved),
            Some(("https://relay.example".to_string(), "SAVED_KEY".to_string())),
            "the committed target and enabled switch survive the warning"
        );
    }

    #[test]
    fn titlebar_defaults_to_native_and_round_trips() {
        assert_eq!(AppSettings::default().titlebar, "native");
        let parsed: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            parsed.titlebar, "native",
            "旧设置文件没有 titlebar 字段 → 视为 native，不能崩"
        );
        let mac: AppSettings = serde_json::from_str(r#"{"titlebar":"mac"}"#).unwrap();
        assert_eq!(mac.titlebar, "mac");
        assert!(serde_json::to_string(&mac)
            .unwrap()
            .contains("\"titlebar\":\"mac\""));
    }
    #[test]
    fn font_fields_default_to_bundled_and_round_trip_camel_case() {
        let parsed: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            parsed.font_family, "",
            "旧设置文件没有 fontFamily 字段 → 视为内置字体，不能崩"
        );
        assert_eq!(parsed.font_file, "");
        assert_eq!(parsed.code_font_family, "");
        assert_eq!(parsed.code_font_file, "");
        let custom: AppSettings = serde_json::from_str(
            r#"{"fontFamily":"custom","fontFile":"/tmp/My Font.ttf","codeFontFamily":"system"}"#,
        )
        .unwrap();
        assert_eq!(custom.font_family, "custom");
        assert_eq!(custom.font_file, "/tmp/My Font.ttf");
        assert_eq!(custom.code_font_family, "system");
        let json = serde_json::to_string(&custom).unwrap();
        assert!(json.contains("\"fontFamily\":\"custom\""));
        assert!(json.contains("\"fontFile\":\"/tmp/My Font.ttf\""));
        assert!(json.contains("\"codeFontFamily\":\"system\""));
    }

    #[test]
    fn network_proxy_defaults_on_and_preserves_saved_choices() {
        for settings in [
            AppSettings::default(),
            serde_json::from_str::<AppSettings>("{}").unwrap(),
        ] {
            assert!(settings.system_proxy_enabled);
            assert_eq!(settings.system_proxy_url.as_deref(), Some("http://127.0.0.1:7897"));
            crate::proxy::validate_proxy_settings(&settings).unwrap();
        }

        let saved: AppSettings = serde_json::from_str(
            r#"{"systemProxyEnabled":false,"systemProxyUrl":"socks5://127.0.0.1:1080"}"#,
        ).unwrap();
        let reopened: AppSettings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert!(!reopened.system_proxy_enabled);
        assert_eq!(reopened.system_proxy_url.as_deref(), Some("socks5://127.0.0.1:1080"));

        // An explicitly cleared address must still fail validation when enabled.
        let cleared: AppSettings = serde_json::from_str(
            r#"{"systemProxyEnabled":true,"systemProxyUrl":null}"#,
        ).unwrap();
        assert!(crate::proxy::validate_proxy_settings(&cleared).is_err());
    }

    #[test]
    fn invalid_proxy_is_reported_before_settings_are_committed() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let mut settings = AppSettings {
            system_proxy_enabled: true,
            system_proxy_url: Some("file:///not-a-network-proxy".to_string()),
            ..AppSettings::default()
        };

        let error = persist_settings_to(&mut settings, &path).unwrap_err();
        assert!(error.contains("unsupported scheme"));
        assert!(
            !path.exists(),
            "pre-commit validation must not write settings"
        );
    }

    /// The key box shows `--------` while authorization is off; a placeholder
    /// (or an empty field, or no configured key at all) must never pair.
    #[test]
    fn pairing_key_rejects_placeholders() {
        assert!(pairing_key_matches("BCDF2345", "bcdf2345"));
        assert!(!pairing_key_matches("BCDF2345", "--------"));
        assert!(!pairing_key_matches("BCDF2345", ""));
        assert!(!pairing_key_matches("", "--------"));
        assert!(!pairing_key_matches("", ""));
        assert!(!pairing_key_matches("BCDF2345", "BCDF2346"));
    }

    #[test]
    fn home_override_expands_tilde_and_rejects_temp() {
        // Tilde expansion is race-safe to assert directly: parallel scanner
        // tests mutate HOME, so validating `~/...` here can spuriously hit
        // the temp-root rejection.
        let expanded = crate::open_app::expand_user_path("~/.codex-cli").unwrap();
        assert!(expanded.is_absolute());
        assert!(expanded.ends_with(".codex-cli"));

        // A fixed absolute path outside any temp root validates as-is.
        let ok = if cfg!(windows) {
            r"C:\ccgui-codex-home-probe"
        } else {
            "/opt/ccgui-codex-home-probe"
        };
        assert_eq!(
            validate_home_override(ok).unwrap(),
            std::path::PathBuf::from(ok)
        );
        assert!(validate_home_override("/tmp/codex-home").is_err());
        assert!(validate_home_override("relative/codex").is_err());
    }

    /// The property the relay's whole gate rests on: a code opens exactly one
    /// pairing. The second device replaying the same string must be turned
    /// away, and the switch being off must admit nobody at all.
    #[test]
    fn a_pairing_key_is_spent_by_the_first_device() {
        let mut settings = AppSettings {
            web_auth_enabled: true,
            web_auth_key: Some("BCDF2345".to_string()),
            ..AppSettings::default()
        };

        assert!(
            spend_pair_key(&mut settings, "bcdf2345"),
            "the first device pairs"
        );
        let fresh = settings.web_auth_key.clone().unwrap();
        assert_ne!(fresh, "BCDF2345", "pairing mints a new code");
        assert!(
            !spend_pair_key(&mut settings, "BCDF2345"),
            "the spent code never pairs a second device"
        );
        assert_eq!(
            settings.web_auth_key.as_deref(),
            Some(fresh.as_str()),
            "a rejected attempt leaves the live code alone"
        );

        settings.web_auth_enabled = false;
        assert!(
            !spend_pair_key(&mut settings, &fresh),
            "with the switch off there is nothing to pair with"
        );
    }

    #[test]
    fn sidebar_chat_list_mode_round_trips_and_normalizes_unknown_values() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let mut settings = AppSettings {
            sidebar_chat_list_mode: Some("recent".to_string()),
            ..AppSettings::default()
        };
        persist_settings_to(&mut settings, &path).unwrap();
        let saved: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.sidebar_chat_list_mode.as_deref(), Some("recent"));

        let mut unknown = AppSettings {
            sidebar_chat_list_mode: Some("invalid-mode".to_string()),
            ..AppSettings::default()
        };
        persist_settings_to(&mut unknown, &path).unwrap();
        assert_eq!(unknown.sidebar_chat_list_mode, None);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sidebarChatListMode"));
    }

    #[test]
    fn appearance_preset_and_accent_round_trip_and_normalize_unknown_values() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let mut settings = AppSettings {
            theme: "Light".to_string(),
            theme_preset: Some(" warm ".to_string()),
            accent_color: Some("Violet".to_string()),
            ..AppSettings::default()
        };
        persist_settings_to(&mut settings, &path).unwrap();
        let saved: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.theme, "light");
        assert_eq!(saved.theme_preset.as_deref(), Some("warm"));
        assert_eq!(saved.accent_color.as_deref(), Some("violet"));

        settings.theme_preset = Some(" OBSIDIAN ".to_string());
        persist_settings_to(&mut settings, &path).unwrap();
        let saved: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.theme_preset.as_deref(), Some("obsidian"));

        settings.theme_preset = Some(" BLACK-RED ".to_string());
        persist_settings_to(&mut settings, &path).unwrap();
        let saved: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.theme_preset.as_deref(), Some("black-red"));
        assert_eq!(saved.accent_color.as_deref(), Some("violet"));

        let mut unknown = AppSettings {
            theme: "bogus".to_string(),
            theme_preset: Some("neon-invalid".to_string()),
            accent_color: Some("crimson".to_string()),
            ..AppSettings::default()
        };
        persist_settings_to(&mut unknown, &path).unwrap();
        assert_eq!(unknown.theme, "system");
        assert_eq!(unknown.theme_preset, None);
        assert_eq!(unknown.accent_color, None);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("themePreset"));
        assert!(!raw.contains("accentColor"));
    }

    #[test]
    fn chat_backdrop_settings_round_trip_and_clamp_out_of_range_values() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");
        let mut settings = AppSettings {
            chat_backdrop: Some(ChatBackdropSettings {
                preset: " SYNTH-HORIZON ".to_string(),
                opacity: 2,
                speed: 240,
                scale: 5,
                scrim: 180,
                color_mode: "CUSTOM".to_string(),
                color_palette: "CYBER-NEON".to_string(),
                custom_color: "#FF8800".to_string(),
                custom_secondary_color: "#00EEFF".to_string(),
                image_file: "  G:/wallpapers/grid.png \0".to_string(),
                blur: 99,
                fit: "REPEAT".to_string(),
                parallax: false,
                scope: "CONVERSATION".to_string(),
                glass_style: "CLEAR".to_string(),
                position_x: 180,
                position_y: 250,
                zoom: 255,
                brightness: 10,
                contrast: 220,
                saturation: 220,
                vignette: 140,
                adaptive_tint: false,
                reading_surface: false,
                recent_images: vec![
                    " G:/wallpapers/a.png ".to_string(),
                    "https://evil.example/bg.png".to_string(),
                    "g:\\wallpapers\\a.png".to_string(),
                ],
            }),
            ..AppSettings::default()
        };
        persist_settings_to(&mut settings, &path).unwrap();
        let saved: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let backdrop = saved.chat_backdrop.unwrap();
        assert_eq!(backdrop.preset, "synth-horizon");
        assert_eq!(backdrop.opacity, 10);
        assert_eq!(backdrop.speed, 200);
        assert_eq!(backdrop.scale, 20);
        assert_eq!(backdrop.scrim, 100);
        assert_eq!(backdrop.color_mode, "custom");
        assert_eq!(backdrop.color_palette, "cyber-neon");
        assert_eq!(backdrop.custom_color, "#ff8800");
        assert_eq!(backdrop.custom_secondary_color, "#00eeff");
        assert_eq!(backdrop.image_file, "");
        assert_eq!(backdrop.blur, 24);
        assert_eq!(backdrop.fit, "repeat");
        assert!(!backdrop.parallax);
        assert_eq!(backdrop.scope, "conversation");
        assert_eq!(backdrop.glass_style, "clear");
        assert_eq!(backdrop.position_x, 100);
        assert_eq!(backdrop.position_y, 100);
        assert_eq!(backdrop.zoom, 180);
        assert_eq!(backdrop.brightness, 50);
        assert_eq!(backdrop.contrast, 140);
        assert_eq!(backdrop.saturation, 160);
        assert_eq!(backdrop.vignette, 100);
        assert!(!backdrop.adaptive_tint);
        assert!(!backdrop.reading_surface);
        assert_eq!(backdrop.recent_images, vec!["G:/wallpapers/a.png".to_string()]);

        // Legacy preset names migrate cleanly onto the curated preset set while
        // backfilling new optical & glass defaults.
        let mut legacy: AppSettings =
            serde_json::from_str(r#"{"chatBackdrop":{"preset":"BAYER-DITHER"}}"#).unwrap();
        assert!(legacy.chat_backdrop.as_ref().unwrap().parallax);
        persist_settings_to(&mut legacy, &path).unwrap();
        let migrated = legacy.chat_backdrop.as_ref().unwrap();
        assert_eq!(migrated.preset, "bayer-wave");
        assert_eq!(migrated.color_mode, "palette");
        assert_eq!(migrated.color_palette, "aurora-borealis");
        assert_eq!(migrated.custom_secondary_color, "#ec4899");
        assert!(migrated.parallax);
        assert_eq!(migrated.scope, "window");
        assert_eq!(migrated.glass_style, "frosted");
        assert_eq!(migrated.blur, 0);
        assert_eq!(migrated.position_x, 50);
        assert_eq!(migrated.position_y, 50);
        assert_eq!(migrated.zoom, 100);
        assert_eq!(migrated.brightness, 100);
        assert_eq!(migrated.contrast, 100);
        assert_eq!(migrated.saturation, 108);
        assert_eq!(migrated.vignette, 28);
        assert!(migrated.adaptive_tint);
        assert!(migrated.reading_surface);

        let mut invalid = AppSettings {
            chat_backdrop: Some(ChatBackdropSettings {
                preset: "unknown-mode".to_string(),
                opacity: 200,
                speed: 175,
                scale: 120,
                scrim: 60,
                color_mode: "rainbow".to_string(),
                color_palette: "nonexistent".to_string(),
                custom_color: "not-a-color".to_string(),
                custom_secondary_color: "also-bad".to_string(),
                image_file: " D:/bg/wave.webp ".to_string(),
                blur: 12,
                fit: "stretch".to_string(),
                parallax: true,
                scope: "everywhere".to_string(),
                glass_style: "metal".to_string(),
                position_x: 50,
                position_y: 50,
                zoom: 50,
                brightness: 200,
                contrast: 10,
                saturation: 10,
                vignette: 28,
                adaptive_tint: true,
                reading_surface: true,
                recent_images: Vec::new(),
            }),
            ..AppSettings::default()
        };
        persist_settings_to(&mut invalid, &path).unwrap();
        let normalized = invalid.chat_backdrop.unwrap();
        assert_eq!(normalized.preset, "aurora-silk");
        assert_eq!(normalized.opacity, 100);
        assert_eq!(normalized.speed, 175);
        assert_eq!(normalized.scale, 100);
        assert_eq!(normalized.color_mode, "palette");
        assert_eq!(normalized.color_palette, "aurora-borealis");
        assert_eq!(normalized.custom_color, "#06b6d4");
        assert_eq!(normalized.custom_secondary_color, "#ec4899");
        assert_eq!(normalized.image_file, "D:/bg/wave.webp");
        assert_eq!(normalized.fit, "cover");
        assert!(normalized.parallax);
        assert_eq!(normalized.scope, "window");
        assert_eq!(normalized.glass_style, "frosted");
        assert_eq!(normalized.zoom, 100);
        assert_eq!(normalized.brightness, 140);
        assert_eq!(normalized.contrast, 70);
        assert_eq!(normalized.saturation, 50);
    }

    #[test]
    fn black_red_selected_row_images_round_trip_dedup_limit_and_legacy_compat() {
        let scratch = Scratch::new();
        let path = scratch.path("settings.json");

        // Legacy settings.json without blackRedSelectedRowImages deserializes cleanly.
        let legacy: AppSettings = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert!(legacy.black_red_selected_row_images.is_empty());

        let mut inputs = vec![
            "  C:/Pictures/P5R/01-joker.png  ".to_string(),
            "c:\\pictures\\p5r\\01-joker.png".to_string(), // duplicate on Windows path key
            "https://example.com/joker.png".to_string(),
            "data:image/png;base64,AAAA".to_string(),
            "file:///C:/Pictures/P5R/02.png".to_string(),
            "bad\0path.png".to_string(),
            "   ".to_string(),
        ];
        for i in 2..=30 {
            inputs.push(format!("C:/Pictures/P5R/{i:02}-member.png"));
        }

        let mut settings = AppSettings {
            theme_preset: Some("black-red".to_string()),
            black_red_selected_row_images: inputs,
            ..AppSettings::default()
        };
        persist_settings_to(&mut settings, &path).unwrap();

        let saved: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved.black_red_selected_row_images.len(),
            MAX_BLACK_RED_SELECTED_ROW_IMAGES
        );
        assert_eq!(
            saved.black_red_selected_row_images[0],
            "C:/Pictures/P5R/01-joker.png"
        );
        assert_eq!(
            saved.black_red_selected_row_images[1],
            "C:/Pictures/P5R/02-member.png"
        );
        assert!(saved
            .black_red_selected_row_images
            .iter()
            .all(|p| !p.starts_with("http") && !p.starts_with("data:") && !p.starts_with("file:")));
    }

    #[test]
    fn leader_claude_account_normalizes_and_rejects_invalid_ids() {
        assert_eq!(normalize_leader_claude_account(None).unwrap(), None);
        assert_eq!(normalize_leader_claude_account(Some("   ")).unwrap(), None);
        assert_eq!(
            normalize_leader_claude_account(Some(" __local_settings_json__ ")).unwrap(),
            Some(crate::config::LOCAL_PROVIDER_ID.to_owned())
        );
        let managed = format!(
            "{}{}",
            crate::claude_profiles::PREFIX,
            uuid::Uuid::new_v4()
        );
        assert_eq!(
            normalize_leader_claude_account(Some(&format!("  {managed}  "))).unwrap(),
            Some(managed)
        );
        for bad in [
            "custom-relay",
            "__claude_profile__not-a-uuid",
            "__local_settings_json__\nspoof",
        ] {
            assert!(normalize_leader_claude_account(Some(bad)).is_err(), "{bad}");
        }
    }
}
#[tauri::command]
pub fn set_window_theme(app: tauri::AppHandle, dark: bool) -> Result<(), String> {
    // Only Windows consumes these; reference unconditionally so macOS/Linux
    // builds don't warn.
    let _ = (&app, dark);
    #[cfg(target_os = "windows")]
    {
        use tauri::{Manager, Theme};
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.set_theme(Some(if dark { Theme::Dark } else { Theme::Light }));
        }
    }
    Ok(())
}

/// 立即重启应用。用于「标题栏样式」这类在启动时按设置建窗、只能重启生效的选项。
#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) -> Result<(), String> {
    crate::main_window_state::flush_main_window(&app);
    crate::handoff::record_restart_resumes_for_active_runs();
    #[cfg(windows)]
    {
        // The old process keeps ownership until it actually exits, but must
        // no longer advertise a window for its replacement to activate.
        crate::startup::withdraw_instance_marker(&app)?;
        app.request_restart();
        Ok(())
    }
    #[cfg(not(windows))]
    app.restart();
}
