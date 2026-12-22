use crate::file_io::{get_startup_file, try_load_file};
use crate::formatter::format_code;
use eframe::egui;
use egui::text::{ByteIndex, CCursor, CCursorRange, LayoutJob};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) const EDITOR_FONT_SIZE: f32 = 15.0;
const GUTTER_RIGHT_PADDING: f32 = 3.0;
const EDITOR_LEFT_PADDING: f32 = 0.0;
const SYNTAX_HIGHLIGHT_LIMIT_BYTES: usize = 512 * 1024;

fn shortcut_bar_frame() -> egui::Frame {
    egui::Frame::new().fill(egui::Color32::from_rgb(250, 251, 252)).stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(229, 232, 236))).corner_radius(egui::CornerRadius::same(0)).inner_margin(egui::Margin::symmetric(8, 3))
}

pub struct MiniEditor {
    code: String,
    saved_code: String,
    file_path: Option<PathBuf>,
    window_title: String,
    theme: egui_extras::syntax_highlighting::CodeTheme,
    last_content_height: f32,
    cached_line_count: usize,
    status_msg: Option<(String, f64)>, // (消息, 过期时间戳)
    search_query: String,
    search_bar_open: bool,
    search_match_index: usize,
    search_match_navigation_started: bool,
    replace_query: String,
    replace_bar_open: bool,
    goto_line_query: String,
    goto_line_bar_open: bool,
    opacity_bar_open: bool,
    window_opacity: f32,
    centered_on_start: bool,
    always_on_top: bool,
    icons: HashMap<&'static str, egui::TextureHandle>,
}

impl MiniEditor {
    pub fn new(ctx: egui::Context) -> Self {
        let (code, file_path) = get_startup_file();
        let title = if let Some(path) = &file_path { format!("{}", path.display()) } else { "".to_owned() };
        let cached_line_count = line_count(&code);
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
        Self {
            saved_code: code.clone(),
            code,
            file_path,
            window_title: title,
            theme: egui_extras::syntax_highlighting::CodeTheme::from_memory(&ctx, &ctx.style_of(egui::Theme::Light)),
            last_content_height: 200.0,
            cached_line_count,
            status_msg: None,
            search_query: String::new(),
            search_bar_open: false,
            search_match_index: 0,
            search_match_navigation_started: false,
            replace_query: String::new(),
            replace_bar_open: false,
            goto_line_query: String::new(),
            goto_line_bar_open: false,
            opacity_bar_open: false,
            window_opacity: 1.0,
            centered_on_start: false,
            always_on_top: false,
            icons: load_icons(&ctx),
        }
    }

    fn load_from_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        if let Some(content) = try_load_file(&path) {
            self.code = content;
            self.saved_code = self.code.clone();
            self.cached_line_count = line_count(&self.code);
            self.file_path = Some(path.clone());
            self.update_window_title(ctx);
        }
    }

    fn update_window_title(&mut self, ctx: &egui::Context) {
        let mut title = self.file_path.as_ref().map(|path| path.display().to_string()).unwrap_or_default();
        if self.file_path.is_some() && self.code != self.saved_code {
            title.push_str(" *");
        }
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    fn set_status(&mut self, msg: String) {
        // 显示 3 秒
        let expire = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() + 3.0;
        // 用 egui 的时间会更准，这里先用系统时间占位，实际会在 ui 里用 ctx.time 刷新
        // 所以我们会在调用处用 ctx.input(|i| i.time) + 3.0 覆盖，这里保留接口
        self.status_msg = Some((msg, expire));
    }

    fn set_status_with_time(&mut self, msg: String, now: f64) {
        self.status_msg = Some((msg, now + 3.0));
    }

    fn icon_image(&self, name: &'static str) -> egui::Image<'static> {
        let handle = self.icons.get(name).or_else(|| self.icons.get("cancel_32.png"));
        let handle = match handle {
            Some(h) => h,
            None => {
                // 理论上不会发生（图标编译期内嵌），返回无内容的空纹理
                return egui::Image::from_texture(egui::load::SizedTexture::new(egui::TextureId::default(), egui::vec2(16.0, 16.0)));
            }
        };
        egui::Image::from_texture(egui::load::SizedTexture::new(handle.id(), egui::vec2(16.0, 16.0)))
    }

    fn do_format(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        match format_code(self.file_path.as_deref(), &self.code) {
            Ok(formatted) => {
                if formatted == self.code {
                    self.set_status_with_time("已是格式化状态".to_owned(), now);
                } else {
                    let old_len = self.code.len();
                    self.code = formatted;
                    self.cached_line_count = line_count(&self.code);
                    // 重置光标到开头，避免越界
                    let id = egui::Id::new("code_editor");
                    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
                        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(0))));
                        state.store(ctx, id);
                    }
                    self.set_status_with_time(format!("格式化完成 ({} -> {} 字节)", old_len, self.code.len()), now);
                }
            }
            Err(e) => {
                self.set_status_with_time(format!("格式化失败: {}", e), now);
            }
        }
    }
}

impl Default for MiniEditor {
    fn default() -> Self {
        Self::new(egui::Context::default())
    }
}

fn ccursor_to_byte(text: &str, cursor: usize) -> usize {
    text.chars().take(cursor).map(char::len_utf8).sum::<usize>().min(text.len())
}
fn find_line_range(text: &str, byte_pos: usize) -> (usize, usize) {
    let bytes = text.as_bytes();
    let mut start = byte_pos.min(bytes.len());
    while start > 0 && bytes[start - 1] != b'\n' {
        start -= 1;
    }
    let mut end = byte_pos.min(bytes.len());
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    (start, end)
}
fn line_count(text: &str) -> usize {
    text.split('\n').count().max(1)
}

fn highlight_search_matches(job: &mut LayoutJob, matches: &[(usize, usize)], active_match_index: usize) {
    if matches.is_empty() {
        return;
    }

    let mut highlighted_sections = Vec::new();
    for section in job.sections.drain(..) {
        let section_start = section.byte_range.start.0;
        let section_end = section.byte_range.end.0;
        let first_match = matches.partition_point(|(_, end)| *end <= section_start);
        let mut boundaries = vec![section_start, section_end];
        for &(start, end) in matches.iter().skip(first_match).take_while(|(start, _)| *start < section_end) {
            boundaries.push(start.max(section_start));
            boundaries.push(end.min(section_end));
        }
        boundaries.sort_unstable();
        boundaries.dedup();

        let mut match_index = first_match;
        for range in boundaries.windows(2) {
            let (start, end) = (range[0], range[1]);
            if start == end {
                continue;
            }
            while matches.get(match_index).is_some_and(|(_, match_end)| *match_end <= start) {
                match_index += 1;
            }

            let mut split_section = section.clone();
            split_section.byte_range = ByteIndex(start)..ByteIndex(end);
            if let Some(&(match_start, match_end)) = matches.get(match_index) {
                if match_start <= start && end <= match_end {
                    split_section.format.background = if match_index == active_match_index { egui::Color32::from_rgb(255, 190, 90) } else { egui::Color32::from_rgb(255, 230, 130) };
                }
            }
            highlighted_sections.push(split_section);
        }
    }
    job.sections = highlighted_sections;
}

// 编译期内嵌 PNG 字节，用 image crate 解码为 ColorImage，
// 一次性上传到纹理管理器得到 TextureHandle 并缓存。
// 使用同步的 ImageSource::Texture，避免 egui 异步加载器未注册 PNG 解码器导致显示占位色块。
fn load_icons(ctx: &egui::Context) -> HashMap<&'static str, egui::TextureHandle> {
    let mut icons = HashMap::new();
    for (name, bytes) in [
        ("previous_32.png", include_bytes!("../assets/previous_32.png").as_slice()),
        ("next_32.png", include_bytes!("../assets/next_32.png").as_slice()),
        ("cancel_32.png", include_bytes!("../assets/cancel_32.png").as_slice()),
        ("replace_32.png", include_bytes!("../assets/replace_32.png").as_slice()),
        ("replace_all_32.png", include_bytes!("../assets/replace_all_32.png").as_slice()),
    ] {
        if let Some(color_image) = decode_png(bytes) {
            let handle = ctx.load_texture(name, color_image, Default::default());
            icons.insert(name, handle);
        }
    }
    icons
}

fn decode_png(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let rgba = img.into_raw();
    Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

fn syntax_language_for_path(path: Option<&std::path::Path>) -> &'static str {
    let Some(path) = path else {
        return "rs";
    };

    match path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
        "rs" => "rs",
        "py" => "python",
        "js" => "js",
        "jsx" => "js",
        "ts" => "typescript",
        "tsx" => "typescript",
        "json" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" => "markdown",
        "html" | "htm" => "html",
        "css" => "css",
        "java" => "java",
        "c" => "c",
        "h" => "c",
        "cpp" | "cc" | "cxx" => "cpp",
        "cs" => "csharp",
        "go" => "go",
        "php" => "php",
        "rb" => "ruby",
        "swift" => "swift",
        "lua" => "lua",
        "sh" => "shell",
        "bash" => "shell",
        "sql" => "sql",
        _ => "rs",
    }
}

fn draw_line_numbers(ctx: &egui::Context, ui: &egui::Ui, gutter_rect: egui::Rect, editor_output: &egui::text_edit::TextEditOutput, count: usize, font: &egui::FontId) {
    let painter = ui.painter_at(gutter_rect);
    let normal_color = egui::Color32::from_rgb(150, 150, 150);
    let galley = Arc::clone(&editor_output.galley);
    let origin = editor_output.galley_pos;
    let active_row = active_editor_row(ctx, editor_output);
    let first_visible = galley.rows.partition_point(|row| origin.y + row.rect().center().y < gutter_rect.min.y - 30.0);
    for (index, row) in galley.rows.iter().enumerate().skip(first_visible).take_while(|(_, row)| origin.y + row.rect().center().y <= gutter_rect.max.y + 30.0) {
        if index >= count {
            break;
        }
        let row_center = origin.y + row.rect().center().y;
        let number = (index + 1).to_string();
        let pos = egui::pos2(gutter_rect.max.x - GUTTER_RIGHT_PADDING, row_center);
        let color = if active_row == Some(index) { egui::Color32::from_rgb(203, 79, 209) } else { normal_color };
        painter.text(pos, egui::Align2::RIGHT_CENTER, number, font.clone(), color);
    }
}

fn active_editor_row(ctx: &egui::Context, output: &egui::text_edit::TextEditOutput) -> Option<usize> {
    let editor_id = egui::Id::new("code_editor");
    if !ctx.memory(|memory| memory.has_focus(editor_id)) {
        return None;
    }
    let state = egui::TextEdit::load_state(ctx, editor_id)?;
    let cursor_range = state.cursor.range(&output.galley)?;
    Some(output.galley.layout_from_cursor(cursor_range.primary).row)
}

fn draw_active_line(ctx: &egui::Context, ui: &egui::Ui, gutter_rect: egui::Rect, output: &egui::text_edit::TextEditOutput) {
    let Some(active_row) = active_editor_row(ctx, output) else {
        return;
    };
    let Some(row) = output.galley.rows.get(active_row) else {
        return;
    };
    let line_rect = egui::Rect::from_min_max(egui::pos2(gutter_rect.min.x, output.galley_pos.y + row.min_y()), egui::pos2(output.response.rect.max.x, output.galley_pos.y + row.max_y()));
    let accent = egui::Color32::from_rgb(120, 119, 255);
    ui.painter().rect_stroke(line_rect, 0.0, egui::Stroke::new(1.0, accent), egui::StrokeKind::Outside);
    ui.painter().vline(line_rect.min.x + 1.0, line_rect.y_range(), egui::Stroke::new(2.0, accent));
}

// === 0.36 核心改动：App 实现 ===
impl eframe::App for MiniEditor {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui.set_opacity(self.window_opacity);
        if !self.centered_on_start {
            if let Some(command) = egui::ViewportCommand::center_on_screen(&ctx) {
                ctx.send_viewport_cmd(command);
                self.centered_on_start = true;
            }
        }
        let editor_font = egui::FontId::new(EDITOR_FONT_SIZE, egui::FontFamily::Monospace);

        // 拖拽文件
        let dropped = ctx.input(|input| if !input.raw.dropped_files.is_empty() { Some(input.raw.dropped_files[0].path().to_path_buf()) } else { None });
        let find_input_id = egui::Id::new("find_input");
        let replace_input_id = egui::Id::new("replace_input");
        let focused_id = ctx.memory(|memory| memory.focused());
        let search_bar_open = self.search_bar_open;
        let replace_bar_open = self.replace_bar_open;
        // 快捷键状态 - Alt+F 需要同时吃掉按键和文本事件，否则会输入 f
        let (ctrl_s, ctrl_d, ctrl_f, ctrl_h, ctrl_w, ctrl_l, ctrl_t, ctrl_o, alt_f, enter_search_focus) = ctx.input_mut(|i| {
            let enter_search_focus = if i.key_pressed(egui::Key::Enter) {
                if search_bar_open && focused_id == Some(find_input_id) {
                    Some(find_input_id)
                } else if replace_bar_open && focused_id == Some(replace_input_id) {
                    Some(replace_input_id)
                } else {
                    None
                }
            } else {
                None
            };
            if enter_search_focus.is_some() {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            }
            let mut alt_f_triggered = false;
            if i.consume_key(egui::Modifiers::ALT, egui::Key::F) {
                alt_f_triggered = true;
            }
            // 关键修复：丢弃 Alt+F 产生的 Text("f") 事件
            if i.modifiers.alt || alt_f_triggered {
                i.events.retain(|ev| {
                    if let egui::Event::Text(t) = ev {
                        if t.eq_ignore_ascii_case("f") {
                            return false;
                        }
                    }
                    true
                });
            }
            let ctrl_s = i.consume_key(egui::Modifiers::CTRL, egui::Key::S);
            let ctrl_d = i.consume_key(egui::Modifiers::CTRL, egui::Key::D);
            let ctrl_f = i.consume_key(egui::Modifiers::CTRL, egui::Key::F);
            let ctrl_h = i.consume_key(egui::Modifiers::CTRL, egui::Key::H);
            let ctrl_w = i.consume_key(egui::Modifiers::CTRL, egui::Key::W);
            let ctrl_l = i.consume_key(egui::Modifiers::CTRL, egui::Key::L);
            let ctrl_t = i.consume_key(egui::Modifiers::CTRL, egui::Key::T);
            let ctrl_o = i.consume_key(egui::Modifiers::CTRL, egui::Key::O);
            (ctrl_s, ctrl_d, ctrl_f, ctrl_h, ctrl_w, ctrl_l, ctrl_t, ctrl_o, alt_f_triggered, enter_search_focus)
        });

        if ctrl_f {
            if self.search_bar_open && !self.replace_bar_open {
                self.search_bar_open = false;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("code_editor")));
            } else {
                self.search_bar_open = true;
                self.replace_bar_open = false;
                self.goto_line_bar_open = false;
                self.search_query.clear();
                self.replace_query.clear();
                self.search_match_index = 0;
                self.search_match_navigation_started = false;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("find_input")));
            }
        }
        if ctrl_h {
            if self.search_bar_open && self.replace_bar_open {
                self.search_bar_open = false;
                self.replace_bar_open = false;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("code_editor")));
            } else {
                self.search_bar_open = true;
                self.replace_bar_open = true;
                self.goto_line_bar_open = false;
                self.search_query.clear();
                self.replace_query.clear();
                self.search_match_index = 0;
                self.search_match_navigation_started = false;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("find_input")));
            }
        }
        if ctrl_l {
            if self.goto_line_bar_open {
                self.goto_line_bar_open = false;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("code_editor")));
            } else {
                self.search_bar_open = false;
                self.replace_bar_open = false;
                self.goto_line_query.clear();
                self.goto_line_bar_open = true;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("goto_line_input")));
            }
        }
        if ctrl_t {
            self.always_on_top = !self.always_on_top;
            let level = if self.always_on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        }
        if ctrl_o {
            if self.opacity_bar_open {
                self.opacity_bar_open = false;
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("code_editor")));
            } else {
                self.search_bar_open = false;
                self.replace_bar_open = false;
                self.goto_line_bar_open = false;
                self.opacity_bar_open = true;
            }
        }
        if ctrl_w {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let mut find_action: Option<i32> = None;
        let mut keep_search_focus = enter_search_focus;

        if let Some(dropped) = dropped {
            self.load_from_path(&ctx, dropped);
        }

        if ctrl_s {
            if let Some(path) = &self.file_path {
                match fs::write(path, &self.code) {
                    Ok(()) => {
                        self.saved_code = self.code.clone();
                        self.set_status(format!("已保存: {}", path.display()));
                    }
                    Err(error) => {
                        self.set_status(format!("保存失败: {}", error));
                    }
                }
            } else {
                self.set_status("未命名文件，无法保存".to_owned());
            }
        }

        if alt_f {
            self.do_format(&ctx);
        }

        // 清理过期消息
        if let Some((_, expire)) = &self.status_msg {
            if ctx.input(|i| i.time) > *expire {
                self.status_msg = None;
            }
        }

        // 中央编辑区 - 0.36 CentralPanel::show 接收 &mut Ui
        egui::CentralPanel::default().frame(egui::Frame::new().fill(egui::Color32::from_rgb(255, 255, 255)).inner_margin(egui::Margin::ZERO)).show(ui, |ui| {
            let mut matches = Vec::new();
            let mut goto_target: Option<usize> = None;
            if self.search_bar_open {
                shortcut_bar_frame().show(ui, |ui| {
                    const CONTROL_HEIGHT: f32 = 24.0;
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let response = ui.add_sized(egui::vec2(220.0, CONTROL_HEIGHT), egui::TextEdit::singleline(&mut self.search_query).id(egui::Id::new("find_input")).hint_text("查找"));
                        if response.changed() {
                            find_action = Some(0);
                            self.search_match_navigation_started = false;
                        }

                        matches = find_matches(&self.code, &self.search_query);
                        if matches.is_empty() {
                            self.search_match_index = 0;
                        } else {
                            self.search_match_index %= matches.len();
                        }
                        let previous_button = ui.add(egui::Button::new(self.icon_image("previous_32.png").tint(if matches.is_empty() { egui::Color32::GRAY } else { egui::Color32::WHITE })).min_size(egui::vec2(24.0, CONTROL_HEIGHT)).fill(egui::Color32::TRANSPARENT).frame(false)).on_hover_text("上一个匹配项");
                        if previous_button.clicked() {
                            if matches.is_empty() {
                                keep_search_focus = Some(previous_button.id);
                            } else {
                                find_action = Some(-1);
                                self.search_match_navigation_started = true;
                                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("find_input")));
                            }
                        }
                        let next_button = ui.add(egui::Button::new(self.icon_image("next_32.png").tint(if matches.is_empty() { egui::Color32::GRAY } else { egui::Color32::WHITE })).min_size(egui::vec2(24.0, CONTROL_HEIGHT)).fill(egui::Color32::TRANSPARENT).frame(false)).on_hover_text("下一个匹配项");
                        if next_button.clicked() {
                            if matches.is_empty() {
                                keep_search_focus = Some(next_button.id);
                            } else {
                                find_action = Some(if self.search_match_navigation_started { 1 } else { 2 });
                                self.search_match_navigation_started = true;
                                ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("find_input")));
                            }
                        }

                        if ui.add(egui::Button::new(self.icon_image("cancel_32.png")).min_size(egui::vec2(24.0, CONTROL_HEIGHT)).fill(egui::Color32::TRANSPARENT).frame(false)).on_hover_text("关闭查找").clicked() || ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                            self.search_bar_open = false;
                            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("code_editor")));
                        }
                        let match_label = if matches.is_empty() { "0 / 0".to_owned() } else { format!("{} / {}", self.search_match_index + 1, matches.len()) };
                        ui.label(egui::RichText::new(match_label).size(12.0));
                    });

                    if self.replace_bar_open {
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.add_sized(egui::vec2(220.0, CONTROL_HEIGHT), egui::TextEdit::singleline(&mut self.replace_query).id(egui::Id::new("replace_input")).hint_text("替换为"));
                            let replace_button = ui.add(egui::Button::new(self.icon_image("replace_32.png").tint(if matches.is_empty() { egui::Color32::GRAY } else { egui::Color32::WHITE })).min_size(egui::vec2(24.0, CONTROL_HEIGHT)).fill(egui::Color32::TRANSPARENT).frame(false)).on_hover_text("替换");
                            if replace_button.clicked() {
                                if matches.is_empty() {
                                    keep_search_focus = Some(replace_button.id);
                                } else {
                                    let match_index = self.search_match_index.min(matches.len() - 1);
                                    let (start, end) = matches[match_index];
                                    self.code.replace_range(start..end, &self.replace_query);
                                    self.cached_line_count = line_count(&self.code);
                                    matches = find_matches(&self.code, &self.search_query);
                                    if matches.is_empty() {
                                        self.search_match_index = 0;
                                    } else {
                                        self.search_match_index = (match_index + matches.len() - 1) % matches.len();
                                        find_action = Some(1);
                                        self.search_match_navigation_started = true;
                                    }
                                    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("replace_input")));
                                }
                            }
                            let replace_all_button = ui.add(egui::Button::new(self.icon_image("replace_all_32.png").tint(if matches.is_empty() { egui::Color32::GRAY } else { egui::Color32::WHITE })).min_size(egui::vec2(24.0, CONTROL_HEIGHT)).fill(egui::Color32::TRANSPARENT).frame(false)).on_hover_text("全部替换");
                            if replace_all_button.clicked() {
                                if matches.is_empty() {
                                    keep_search_focus = Some(replace_all_button.id);
                                } else {
                                    let count = matches.len();
                                    self.code = self.code.replace(&self.search_query, &self.replace_query);
                                    self.cached_line_count = line_count(&self.code);
                                    matches = find_matches(&self.code, &self.search_query);
                                    self.search_match_index = 0;
                                    self.search_match_navigation_started = false;
                                    find_action = Some(0);
                                    self.set_status_with_time(format!("已替换 {} 处", count), ctx.input(|input| input.time));
                                    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("replace_input")));
                                }
                            }
                        });
                    }
                });
            }

            if self.goto_line_bar_open {
                const CONTROL_HEIGHT: f32 = 24.0;
                let mut goto_success = false;
                shortcut_bar_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add_sized(egui::vec2(220.0, CONTROL_HEIGHT), egui::TextEdit::singleline(&mut self.goto_line_query).id(egui::Id::new("goto_line_input")).hint_text("行号"));
                        if ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                            goto_success = true;
                        }
                        if ui.add_sized(egui::vec2(24.0, CONTROL_HEIGHT), egui::Button::new(self.icon_image("next_32.png")).min_size(egui::vec2(24.0, CONTROL_HEIGHT)).fill(egui::Color32::TRANSPARENT).frame(false)).clicked() {
                            goto_success = true;
                            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("goto_line_input")));
                        }
                        if ui.add(egui::Button::new(self.icon_image("cancel_32.png")).min_size(egui::vec2(24.0, CONTROL_HEIGHT)).fill(egui::Color32::TRANSPARENT).frame(false)).on_hover_text("关闭").clicked() || ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                            self.goto_line_bar_open = false;
                            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("code_editor")));
                        }
                    });
                });

                if goto_success {
                    match self.goto_line_query.trim().parse::<usize>() {
                        Ok(line) if (1..=self.cached_line_count).contains(&line) => {
                            let target_line = line;
                            // 计算该行起始位置的字符序号（CCursor 单位），供后续定位
                            let mut byte_pos = 0;
                            let mut line_idx = 1;
                            for (idx, b) in self.code.bytes().enumerate() {
                                if line_idx == target_line {
                                    byte_pos = idx;
                                    break;
                                }
                                if b == b'\n' {
                                    line_idx += 1;
                                }
                            }
                            if target_line == self.cached_line_count && !self.code.is_empty() && !self.code.ends_with('\n') {
                                byte_pos = self.code.len();
                            }
                            let char_idx = self.code[..byte_pos].chars().count();
                            goto_target = Some(char_idx);
                            self.goto_line_bar_open = false;
                            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("code_editor")));
                        }
                        Ok(_) => {
                            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("goto_line_input")));
                        }
                        Err(_) => {
                            self.set_status_with_time("请输入有效的行号".to_owned(), ctx.input(|input| input.time));
                        }
                    }
                }
            }

            if self.opacity_bar_open {
                const CONTROL_HEIGHT: f32 = 24.0;
                let mut close_opacity_bar = false;
                shortcut_bar_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add_sized(egui::vec2(220.0, CONTROL_HEIGHT), egui::Slider::new(&mut self.window_opacity, 0.2..=1.0).show_value(false));
                        ui.label(egui::RichText::new(format!("{:.0}%", self.window_opacity * 100.0)).size(12.0));
                        if ui.add(egui::Button::new(self.icon_image("cancel_32.png")).min_size(egui::vec2(24.0, CONTROL_HEIGHT)).fill(egui::Color32::TRANSPARENT).frame(false)).on_hover_text("关闭透明度调整").clicked() || ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                            close_opacity_bar = true;
                        }
                    });
                });
                if close_opacity_bar {
                    self.opacity_bar_open = false;
                    ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("code_editor")));
                }
            }

            if !self.search_bar_open {
                matches.clear();
            }
            if matches.is_empty() {
                self.search_match_index = 0;
            } else {
                self.search_match_index %= matches.len();
            }
            let find_target = if let Some(action) = find_action.filter(|_| !matches.is_empty()) {
                if action == 0 {
                    self.search_match_index = 0;
                } else if action < 0 {
                    self.search_match_index = if self.search_match_index == 0 { matches.len() - 1 } else { self.search_match_index - 1 };
                } else if action == 1 {
                    self.search_match_index = (self.search_match_index + 1) % matches.len();
                }
                Some(matches[self.search_match_index])
            } else {
                None
            };

            egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded).id_salt("editor_outer_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                let count = self.cached_line_count;
                let max_digits = count.to_string().len().max(2);
                // 0.36 获取字体宽度方式
                let char_width = ui.fonts_mut(|fonts| fonts.glyph_width(&editor_font, '0'));
                let gutter_width = (max_digits as f32 * char_width + GUTTER_RIGHT_PADDING + 8.0).max(44.0);

                ui.horizontal_top(|ui| {
                    let gutter_height = self.last_content_height.max(20.0);
                    let (gutter_rect, _) = ui.allocate_exact_size(egui::vec2(gutter_width, gutter_height), egui::Sense::hover());
                    let line_color = egui::Color32::from_rgb(0xff, 0xff, 0xff);
                    let (divider_rect, _) = ui.allocate_exact_size(egui::vec2(1.0, gutter_height), egui::Sense::hover());
                    ui.painter().vline(divider_rect.center().x, divider_rect.y_range(), (1.0, line_color));

                    let mut editor_output_opt = None;
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(EDITOR_LEFT_PADDING as i8, 0)).show(ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        let highlight_syntax = self.code.len() <= SYNTAX_HIGHLIGHT_LIMIT_BYTES;
                        let mut layouter = {
                            let theme = self.theme.clone();
                            let language = syntax_language_for_path(self.file_path.as_deref());
                            let search_matches = if self.search_bar_open { matches.clone() } else { Vec::new() };
                            let active_match_index = self.search_match_index;
                            move |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap_width: f32| {
                                let mut job = if highlight_syntax {
                                    egui_extras::syntax_highlighting::highlight(ui.ctx(), &ui.ctx().style_of(egui::Theme::Light), &theme, text.as_str(), language)
                                } else {
                                    let mut job = egui::text::LayoutJob::default();
                                    job.append(
                                        text.as_str(),
                                        0.0,
                                        egui::TextFormat {
                                            font_id: egui::FontId::new(EDITOR_FONT_SIZE, egui::FontFamily::Monospace),
                                            color: ui.visuals().text_color(),
                                            ..Default::default()
                                        },
                                    );
                                    job
                                };
                                highlight_search_matches(&mut job, &search_matches, active_match_index);
                                for section in &mut job.sections {
                                    section.format.font_id.size = EDITOR_FONT_SIZE;
                                }
                                job.wrap.max_width = f32::INFINITY;
                                job.wrap.break_anywhere = false;
                                job.keep_trailing_whitespace = true;
                                ui.fonts_mut(|fonts| fonts.layout_job(job))
                            }
                        };
                        let scroll_output = egui::ScrollArea::horizontal().id_salt("editor_horizontal_scroll").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded).show(ui, |ui| {
                            let output = egui::TextEdit::multiline(&mut self.code).id(egui::Id::new("code_editor")).font(egui::TextStyle::Monospace).code_editor().desired_width(f32::INFINITY).frame(egui::Frame::NONE).lock_focus(true).layouter(&mut layouter).show(ui);
                            if output.response.changed() {
                                self.cached_line_count = output.galley.rows.len().max(1);
                            }
                            let content_width = output.galley.intrinsic_size().x;
                            let viewport_width = output.text_clip_rect.width();
                            if content_width > viewport_width + 1.0 {
                                ui.set_min_width(content_width);
                            }
                            output
                        });
                        let output = scroll_output.inner;
                        if output.response.dragged_by(egui::PointerButton::Primary) {
                            let pointer_pos = ctx.input(|input| input.pointer.interact_pos());
                            if let Some(pointer_pos) = pointer_pos {
                                let edge_width = 24.0;
                                let direction = if pointer_pos.x >= scroll_output.inner_rect.right() - edge_width {
                                    1.0
                                } else if pointer_pos.x <= scroll_output.inner_rect.left() + edge_width {
                                    -1.0
                                } else {
                                    0.0
                                };
                                if direction != 0.0 {
                                    let max_offset = (scroll_output.content_size.x - scroll_output.inner_rect.width()).max(0.0);
                                    let step = (ctx.input(|input| input.stable_dt) * 720.0).clamp(8.0, 36.0);
                                    let mut state = scroll_output.state;
                                    let previous_offset = state.offset.x;
                                    state.offset.x = (state.offset.x + direction * step).clamp(0.0, max_offset);
                                    if state.offset.x != previous_offset {
                                        state.store(&ctx, scroll_output.id);
                                        ctx.request_repaint();
                                    }
                                }
                            }
                        }
                        editor_output_opt = Some(output);
                    });

                    if let Some(output) = editor_output_opt.as_ref() {
                        self.last_content_height = output.galley.size().y.max(200.0);
                        let adjusted_gutter = egui::Rect::from_min_size(egui::pos2(gutter_rect.min.x, output.galley_pos.y), egui::vec2(gutter_width, self.last_content_height));
                        draw_active_line(&ctx, ui, adjusted_gutter, output);
                        draw_line_numbers(&ctx, ui, adjusted_gutter, output, count, &editor_font);
                        if let Some((start, end)) = find_target.filter(|_| find_action != Some(0)) {
                            let start_char = self.code[..start].chars().count();
                            let end_char = self.code[..end].chars().count();
                            let editor_id = egui::Id::new("code_editor");
                            if let Some(mut state) = egui::TextEdit::load_state(&ctx, editor_id) {
                                state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(start_char), CCursor::new(end_char))));
                                state.store(&ctx, editor_id);
                                if keep_search_focus.is_none() {
                                    output.response.request_focus();
                                }
                                if let Some(row) = output.galley.rows.get(output.galley.layout_from_cursor(CCursor::new(start_char)).row) {
                                    let row_rect = row.rect().translate(output.galley_pos.to_vec2());
                                    if keep_search_focus.is_none() {
                                        ui.scroll_to_rect(row_rect, Some(egui::Align::Center));
                                    }
                                }
                            }
                        }
                        if ui.memory(|memory| memory.focused().is_none()) && keep_search_focus.is_none() {
                            output.response.request_focus();
                        }
                        if let Some(target_char) = goto_target {
                            let editor_id = egui::Id::new("code_editor");
                            if let Some(mut state) = egui::TextEdit::load_state(&ctx, editor_id) {
                                let clamped = target_char.min(self.code.chars().count());
                                state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(clamped))));
                                state.store(&ctx, editor_id);
                                output.response.request_focus();
                                if let Some(row) = output.galley.rows.get(output.galley.layout_from_cursor(CCursor::new(clamped)).row) {
                                    let row_rect = row.rect().translate(output.galley_pos.to_vec2());
                                    ui.scroll_to_rect(row_rect, Some(egui::Align::Center));
                                }
                            }
                            goto_target = None;
                        }
                        if ctrl_d {
                            delete_current_line(&ctx, &mut self.code, output);
                            self.cached_line_count = line_count(&self.code);
                        }
                    }
                });
            });
        });
        if let Some(focus_id) = keep_search_focus {
            ctx.memory_mut(|memory| memory.request_focus(focus_id));
        }
        self.update_window_title(&ctx);
    }
}

fn find_matches(text: &str, query: &str) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    text.match_indices(query).map(|(start, matched)| (start, start + matched.len())).collect()
}

fn delete_current_line(ctx: &egui::Context, code: &mut String, output: &egui::text_edit::TextEditOutput) {
    let id = egui::Id::new("code_editor");
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        if let Some(range) = state.cursor.range(&output.galley) {
            let byte_index = ccursor_to_byte(code, range.primary.index.into());
            let (start, end) = find_line_range(code, byte_index);
            let is_last_line = end == code.len();
            let removes_previous_newline = is_last_line && start > 0 && code.as_bytes()[start - 1] == b'\n';
            let delete_start = if removes_previous_newline { start - 1 } else { start };
            let mut new_code = String::with_capacity(code.len());
            new_code.push_str(&code[..delete_start]);
            if end < code.len() {
                let next = if code[end..].starts_with('\n') { end + 1 } else { end };
                new_code.push_str(&code[next..]);
            }
            *code = new_code;
            let new_cursor = if removes_previous_newline { code.chars().count() } else { code[..delete_start.min(code.len())].chars().count() };
            state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(new_cursor))));
            state.store(ctx, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_every_search_match_and_marks_the_active_one() {
        let text = "内容 needle 内容 needle";
        let mut job = LayoutJob::simple(text.to_owned(), egui::FontId::default(), egui::Color32::WHITE, f32::INFINITY);
        let matches = find_matches(text, "needle");

        highlight_search_matches(&mut job, &matches, 1);

        assert_eq!(job.text, text);
        assert_eq!(job.format_at_byte(ByteIndex(matches[0].0)).background, egui::Color32::from_rgb(255, 230, 130));
        assert_eq!(job.format_at_byte(ByteIndex(matches[1].0)).background, egui::Color32::from_rgb(255, 190, 90));
        assert_eq!(job.format_at_byte(ByteIndex(0)).background, egui::Color32::TRANSPARENT);
        job.debug_sanity_check();
    }
}
