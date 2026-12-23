#[cfg(not(test))]
use crate::state::copy_text_to_clipboard;
use crate::state::format_bytes;
use crate::ui::{
    Palette, SPACE_2, SPACE_3, SPACE_4, TEXT_2XS, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind, ToastState,
    apple_field_shell, apple_filled_btn, apple_ghost_btn, apple_icon_btn, apple_pill_chip,
    apple_primary_btn, apple_tool_header, floating_shadow, font_mono, icon_label_btn, inline_error,
    readonly_line, render_toast_overlay, status_badge, surface_card, tool_header_h, with_tip,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::input::{
    Editor, EditorState, FoldRange, Input, InputEvent, InputState, Paste, Rope,
};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ElementExt as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use suntools_plugin::json::format_json;
use suntools_tools::curl_tool::{
    BodyMode, CurlRequest, CurlResponse, HttpMethod, KeyValueRow, ResponseBody, apply_query_params,
    execute_request, extract_query_params, is_curl_command, normalize_url, parse_curl_command,
    parse_curl_or_url, to_curl_command,
};

type ExecuteFn = fn(&CurlRequest, &AtomicBool) -> Result<CurlResponse, String>;

const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
const MAX_HTML_HIGHLIGHT_BYTES: usize = 64 * 1024;
const MAX_SOFT_WRAP_BYTES: usize = 256 * 1024;
const MAX_SOFT_WRAP_LINE_BYTES: usize = 4096;
const SPLIT_MIN_REQ_H: f32 = 108.0;
const SPLIT_MIN_RES_H: f32 = 120.0;
const SPLIT_HANDLE_H: f32 = 7.0;
const METHOD_SELECT_WIDTH: f32 = 104.0;

struct SplitDrag {
    start_mouse_y: f32,
    start_req_h: f32,
    notified_for_frame: bool,
}

fn rope_is_blank(rope: &Rope) -> bool {
    rope.chunks().all(|c| c.trim().is_empty())
}

fn should_soft_wrap(text: &str) -> bool {
    if text.len() > MAX_SOFT_WRAP_BYTES {
        return false;
    }
    let mut line_len = 0usize;
    for &b in text.as_bytes() {
        if b == b'\n' {
            line_len = 0;
        } else {
            line_len += 1;
            if line_len > MAX_SOFT_WRAP_LINE_BYTES {
                return false;
            }
        }
    }
    true
}

fn effective_editor_language(text: &str, lang: Option<&'static str>) -> Option<&'static str> {
    let lang = lang?;
    let limit = if lang == "html" {
        MAX_HTML_HIGHLIGHT_BYTES
    } else {
        MAX_HIGHLIGHT_BYTES
    };
    (text.len() <= limit).then_some(lang)
}

/// Fast single-pass JSON fold range scanner for pretty-printed JSON responses so gutter
/// chevrons and one-click folding work immediately (including responses above the syntax
/// highlighting threshold).
fn json_fold_ranges(text: &str) -> Vec<FoldRange> {
    let mut stack: Vec<usize> = Vec::new();
    let mut ranges: Vec<FoldRange> = Vec::new();
    let mut line = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for &b in text.as_bytes() {
        if b == b'\n' {
            line += 1;
            escaped = false;
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => stack.push(line),
            b'}' | b']' => {
                if let Some(start) = stack.pop()
                    && line.saturating_sub(start) >= 2
                {
                    ranges.push(FoldRange::new(start, line));
                }
            }
            _ => {}
        }
    }
    ranges.sort_by_key(|r| (r.start_line, std::cmp::Reverse(r.end_line)));
    ranges.dedup_by_key(|r| r.start_line);
    ranges
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum RequestTab {
    #[default]
    Params,
    Headers,
    Body,
}

impl RequestTab {
    fn index(self) -> usize {
        match self {
            Self::Params => 0,
            Self::Headers => 1,
            Self::Body => 2,
        }
    }

    fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::Headers,
            2 => Self::Body,
            _ => Self::Params,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ResponseTab {
    #[default]
    Body,
    Headers,
}

impl ResponseTab {
    fn index(self) -> usize {
        match self {
            Self::Body => 0,
            Self::Headers => 1,
        }
    }

    fn from_index(idx: usize) -> Self {
        if idx == 1 { Self::Headers } else { Self::Body }
    }
}

enum RequestStatus {
    Idle,
    Loading {
        host: String,
        cancel: Arc<AtomicBool>,
        _task: Task<()>,
    },
    Failed(String),
    Ready(CurlResponse),
}

/// Owns the in-flight request and latest response so detaching to an independent window
/// transfers live state without re-sending the HTTP request.
struct CurlSession {
    status: RequestStatus,
    seq: u64,
    exec: ExecuteFn,
}

impl Drop for CurlSession {
    fn drop(&mut self) {
        if let RequestStatus::Loading { cancel, .. } = &self.status {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl CurlSession {
    fn new(exec: ExecuteFn) -> Self {
        Self {
            status: RequestStatus::Idle,
            seq: 0,
            exec,
        }
    }

    fn is_loading(&self) -> bool {
        matches!(self.status, RequestStatus::Loading { .. })
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let RequestStatus::Loading { cancel, .. } = &self.status {
            cancel.store(true, Ordering::Relaxed);
        }
        self.seq = self.seq.wrapping_add(1);
        self.status = RequestStatus::Idle;
        cx.notify();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.cancel(cx);
    }

    fn send(&mut self, req: CurlRequest, cx: &mut Context<Self>) {
        if let RequestStatus::Loading { cancel, .. } = &self.status {
            cancel.store(true, Ordering::Relaxed);
        }
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;

        let effective = req.effective_url();
        let host = match normalize_url(&effective) {
            Ok(parsed) => parsed.host_str().unwrap_or("服务器").to_owned(),
            Err(message) => {
                self.status = RequestStatus::Failed(message);
                cx.notify();
                return;
            }
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let exec = self.exec;
        let task = super::background(
            cx,
            false,
            move || exec(&req, &cancel_bg),
            move |session, result, cx| {
                if session.seq != seq {
                    return;
                }
                session.status = match result {
                    Ok(response) => RequestStatus::Ready(response),
                    Err(message) => RequestStatus::Failed(message),
                };
                cx.notify();
            },
        );
        self.status = RequestStatus::Loading {
            host,
            cancel,
            _task: task,
        };
        cx.notify();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KvKind {
    Params,
    Headers,
    Form,
}

struct KvRowUi {
    id: u64,
    enabled: bool,
    key: Entity<InputState>,
    value: Entity<InputState>,
    _subs: [Subscription; 2],
}

pub struct CurlView {
    embedded: bool,
    method: HttpMethod,
    method_menu_open: bool,
    url_input: Entity<InputState>,
    suppress_url_sync: bool,
    suppress_param_sync: bool,
    req_tab: RequestTab,
    res_tab: ResponseTab,
    next_row_id: u64,
    params: Vec<KvRowUi>,
    headers: Vec<KvRowUi>,
    form_fields: Vec<KvRowUi>,
    params_scroll: UniformListScrollHandle,
    headers_scroll: UniformListScrollHandle,
    form_scroll: UniformListScrollHandle,
    res_headers_scroll: UniformListScrollHandle,
    body_mode: BodyMode,
    body_draft: String,
    body_editor: Option<Entity<EditorState>>,
    split_req_h: f32,
    split_container_h: Rc<Cell<f32>>,
    split_drag: Option<SplitDrag>,
    import_warnings: Vec<String>,
    session: Entity<CurlSession>,
    response_pretty: bool,
    response_folded: bool,
    response_editor: Option<Entity<EditorState>>,
    response_header_fields: Vec<(SharedString, Entity<InputState>)>,
    synced_response_key: Option<(u64, bool)>,
    synced_headers_seq: Option<u64>,
    toast: ToastState,
    _subs: [Subscription; 2],
}

fn new_body_editor(
    mode: BodyMode,
    value: String,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let wrap = should_soft_wrap(&value);
    let lang = (mode == BodyMode::Json && value.len() <= MAX_HIGHLIGHT_BYTES).then_some("json");
    cx.new(|cx| {
        let mut state = EditorState::new(window, cx)
            .line_number(true)
            .soft_wrap(wrap)
            .folding(false)
            .placeholder(match mode {
                BodyMode::Json => "输入 JSON 请求体，例如 {\"key\": \"value\"}…",
                _ => "输入原始请求体内容…",
            });
        if let Some(language) = lang {
            state = state.language(language);
        }
        state.default_value(value)
    })
}

fn new_response_editor(
    text: String,
    lang: Option<&'static str>,
    enable_json_folding: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let wrap = should_soft_wrap(&text);
    let effective_lang = effective_editor_language(&text, lang);
    let precomputed_folds = enable_json_folding.then(|| json_fold_ranges(&text));
    cx.new(|cx| {
        let mut state = EditorState::new(window, cx)
            .line_number(true)
            .soft_wrap(wrap)
            .folding(enable_json_folding);
        if let Some(language) = effective_lang {
            state = state.language(language);
        }
        state = state.default_value(text);
        if let Some(folds) = precomputed_folds
            && !folds.is_empty()
        {
            state.apply_highlighter_fold_candidates(folds, cx);
        }
        state
    })
}

fn method_color(method: HttpMethod, p: &Palette) -> Hsla {
    match method {
        HttpMethod::Get => p.success,
        HttpMethod::Post => p.warning,
        HttpMethod::Put => p.brand_text,
        HttpMethod::Patch => rgb(if p.is_dark { 0xC084FC } else { 0x7C3AED }).into(),
        HttpMethod::Delete => p.danger,
        HttpMethod::Head | HttpMethod::Options => p.text_secondary,
    }
}

fn status_colors(code: u16, p: &Palette) -> (Hsla, Hsla) {
    match code {
        200..=299 => (p.success, p.success_soft),
        300..=399 => (p.brand_text, p.brand_soft),
        400..=499 => (p.warning, p.warning_soft),
        500..=599 => (p.danger, p.danger_soft),
        _ => (p.text_secondary, p.fill_secondary),
    }
}

fn format_elapsed(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", ms as f64 / 1000.0)
    }
}

impl CurlView {
    pub fn new(
        initial: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let session = cx.new(|_| CurlSession::new(execute_request));
        let mut req = CurlRequest::default();
        let mut warnings = Vec::new();
        if let Some(raw) = initial {
            match parse_curl_or_url(&raw) {
                Ok(parsed) => {
                    req = parsed.request;
                    warnings = parsed.warnings;
                }
                Err(_) => {
                    req.url = raw;
                }
            }
        }
        let initial_tab = default_req_tab(&req);
        Self::build(
            req,
            warnings,
            initial_tab,
            ResponseTab::Body,
            true,
            session,
            embedded,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        req: CurlRequest,
        import_warnings: Vec<String>,
        req_tab: RequestTab,
        res_tab: ResponseTab,
        response_pretty: bool,
        session: Entity<CurlSession>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入请求 URL，或直接粘贴 curl 命令…")
                .default_value(req.url.clone())
        });
        let (body_editor, body_draft) = if matches!(req.body_mode, BodyMode::Json | BodyMode::Text)
        {
            (
                Some(new_body_editor(req.body_mode, req.body, window, cx)),
                String::new(),
            )
        } else {
            (None, req.body)
        };

        let mut prev_url = url_input.read(cx).text().clone();
        let sub_url = cx.subscribe_in(
            &url_input,
            window,
            move |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).text();
                    if &prev_url == text {
                        return;
                    }
                    prev_url = text.clone();
                    if !this.suppress_url_sync {
                        let has_query = text.chunks().any(|c| c.contains('?'));
                        if has_query || this.params.iter().any(|r| r.enabled) {
                            let val = text.to_string();
                            if this.sync_params_from_url(&val, window, cx) {
                                cx.notify();
                            }
                        }
                    }
                }
                InputEvent::PressEnter { .. } if !input.read(cx).is_composing() => {
                    this.send_request(cx);
                }
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
                _ => {}
            },
        );
        let sub_session = cx.observe(&session, |_, _, cx| cx.notify());

        let mut view = Self {
            embedded,
            method: req.method,
            method_menu_open: false,
            url_input,
            suppress_url_sync: false,
            suppress_param_sync: false,
            req_tab,
            res_tab,
            next_row_id: 1,
            params: Vec::new(),
            headers: Vec::new(),
            form_fields: Vec::new(),
            params_scroll: UniformListScrollHandle::new(),
            headers_scroll: UniformListScrollHandle::new(),
            form_scroll: UniformListScrollHandle::new(),
            res_headers_scroll: UniformListScrollHandle::new(),
            body_mode: req.body_mode,
            body_draft,
            body_editor,
            split_req_h: if embedded { 168.0 } else { 240.0 },
            split_container_h: Rc::new(Cell::new(0.0)),
            split_drag: None,
            import_warnings,
            session,
            response_pretty,
            response_folded: false,
            response_editor: None,
            response_header_fields: Vec::new(),
            synced_response_key: None,
            synced_headers_seq: None,
            toast: ToastState::default(),
            _subs: [sub_url, sub_session],
        };
        for row in req.params {
            let ui = view.make_kv_row(KvKind::Params, row, window, cx);
            view.params.push(ui);
        }
        for row in req.headers {
            let ui = view.make_kv_row(KvKind::Headers, row, window, cx);
            view.headers.push(ui);
        }
        for row in req.form_fields {
            let ui = view.make_kv_row(KvKind::Form, row, window, cx);
            view.form_fields.push(ui);
        }
        view.url_input.update(cx, |s, cx| s.focus(window, cx));
        view
    }

    pub fn is_composing(&self, cx: &App) -> bool {
        self.url_input.read(cx).is_composing()
            || self
                .body_editor
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing())
            || self
                .params
                .iter()
                .chain(self.headers.iter())
                .chain(self.form_fields.iter())
                .any(|r| r.key.read(cx).is_composing() || r.value.read(cx).is_composing())
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.url_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let req = self.snapshot_request(cx);
        let warnings = self.import_warnings.clone();
        let req_tab = self.req_tab;
        let res_tab = self.res_tab;
        let response_pretty = self.response_pretty;
        let session = self.session.clone();
        Box::new(move |window, cx| {
            cx.new(|cx| {
                Self::build(
                    req,
                    warnings,
                    req_tab,
                    res_tab,
                    response_pretty,
                    session,
                    false,
                    window,
                    cx,
                )
            })
            .into()
        })
    }

    fn make_kv_row(
        &mut self,
        kind: KvKind,
        row: KeyValueRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> KvRowUi {
        let id = self.next_row_id;
        self.next_row_id = self.next_row_id.wrapping_add(1);
        let (key_ph, val_ph) = match kind {
            KvKind::Params => ("参数名", "参数值"),
            KvKind::Headers => ("Header 名称，如 Authorization", "Header 值"),
            KvKind::Form => ("字段名", "字段值"),
        };
        let mut was_blank = row.key.trim().is_empty();
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(key_ph)
                .default_value(row.key)
        });
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(val_ph)
                .default_value(row.value)
        });
        let sub_k = cx.subscribe_in(&key, window, move |this, state, ev: &InputEvent, w, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            if kind == KvKind::Params {
                if !this.suppress_param_sync {
                    this.sync_url_from_params(w, cx);
                }
            } else if kind == KvKind::Headers {
                let is_blank = rope_is_blank(state.read(cx).text());
                if is_blank != was_blank {
                    was_blank = is_blank;
                    cx.notify();
                }
            }
        });
        let sub_v = cx.subscribe_in(&value, window, move |this, _, ev: &InputEvent, w, cx| {
            if matches!(ev, InputEvent::Change)
                && kind == KvKind::Params
                && !this.suppress_param_sync
            {
                this.sync_url_from_params(w, cx);
            }
        });
        KvRowUi {
            id,
            enabled: row.enabled,
            key,
            value,
            _subs: [sub_k, sub_v],
        }
    }

    fn kv_list(&self, kind: KvKind) -> &[KvRowUi] {
        match kind {
            KvKind::Params => &self.params,
            KvKind::Headers => &self.headers,
            KvKind::Form => &self.form_fields,
        }
    }

    fn kv_list_mut(&mut self, kind: KvKind) -> &mut Vec<KvRowUi> {
        match kind {
            KvKind::Params => &mut self.params,
            KvKind::Headers => &mut self.headers,
            KvKind::Form => &mut self.form_fields,
        }
    }

    fn kv_scroll(&self, kind: KvKind) -> &UniformListScrollHandle {
        match kind {
            KvKind::Params => &self.params_scroll,
            KvKind::Headers => &self.headers_scroll,
            KvKind::Form => &self.form_scroll,
        }
    }

    fn snapshot_kv(rows: &[KvRowUi], cx: &App) -> Vec<KeyValueRow> {
        rows.iter()
            .map(|r| KeyValueRow {
                enabled: r.enabled,
                key: r.key.read(cx).text().to_string(),
                value: r.value.read(cx).text().to_string(),
            })
            .collect()
    }

    fn current_body_text(&self, cx: &App) -> String {
        match &self.body_editor {
            Some(editor) => editor.read(cx).text().to_string(),
            None => self.body_draft.clone(),
        }
    }

    fn snapshot_request(&self, cx: &App) -> CurlRequest {
        CurlRequest {
            method: self.method,
            url: self.url_input.read(cx).text().to_string(),
            params: Self::snapshot_kv(&self.params, cx),
            headers: Self::snapshot_kv(&self.headers, cx),
            body_mode: self.body_mode,
            body: self.current_body_text(cx),
            form_fields: Self::snapshot_kv(&self.form_fields, cx),
        }
    }

    /// Updates enabled `Params` rows in place from `url`, avoiding entity churn on every keystroke.
    /// Returns `true` only when the visible tab badge or row structure changed.
    fn sync_params_from_url(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let extracted = extract_query_params(url);
        let enabled_indices: Vec<usize> = self
            .params
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.enabled.then_some(i))
            .collect();

        let exact_match = enabled_indices.len() == extracted.len()
            && enabled_indices
                .iter()
                .zip(extracted.iter())
                .all(|(&idx, next)| {
                    let row = &self.params[idx];
                    row.key.read(cx).text() == next.key.as_str()
                        && row.value.read(cx).text() == next.value.as_str()
                });
        if exact_match {
            return false;
        }

        let prev_non_empty = enabled_indices
            .iter()
            .filter(|&&idx| !rope_is_blank(self.params[idx].key.read(cx).text()))
            .count();

        self.suppress_param_sync = true;
        let common = enabled_indices.len().min(extracted.len());
        for i in 0..common {
            let idx = enabled_indices[i];
            let next = &extracted[i];
            if self.params[idx].key.read(cx).text() != next.key.as_str() {
                self.params[idx]
                    .key
                    .update(cx, |s, cx| s.set_value(next.key.clone(), window, cx));
            }
            if self.params[idx].value.read(cx).text() != next.value.as_str() {
                self.params[idx]
                    .value
                    .update(cx, |s, cx| s.set_value(next.value.clone(), window, cx));
            }
        }

        let mut structure_changed = false;
        if extracted.len() > enabled_indices.len() {
            structure_changed = true;
            let insert_at = self
                .params
                .iter()
                .position(|r| !r.enabled)
                .unwrap_or(self.params.len());
            for (offset, row) in extracted.into_iter().skip(common).enumerate() {
                let ui = self.make_kv_row(KvKind::Params, row, window, cx);
                self.params.insert(insert_at + offset, ui);
            }
        } else if enabled_indices.len() > extracted.len() {
            structure_changed = true;
            for &idx in enabled_indices[common..].iter().rev() {
                self.params.remove(idx);
            }
        }
        self.suppress_param_sync = false;

        let next_non_empty = self
            .params
            .iter()
            .filter(|r| r.enabled && !rope_is_blank(r.key.read(cx).text()))
            .count();
        structure_changed || prev_non_empty != next_non_empty
    }

    fn sync_url_from_params(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current_url = self.url_input.read(cx).text().to_string();
        let params = Self::snapshot_kv(&self.params, cx);
        let next_url = apply_query_params(&current_url, &params);
        if next_url != current_url {
            self.suppress_url_sync = true;
            self.url_input
                .update(cx, |s, cx| s.set_value(next_url, window, cx));
            self.suppress_url_sync = false;
        }
        cx.notify();
    }

    fn add_kv_row(&mut self, kind: KvKind, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.make_kv_row(kind, KeyValueRow::new("", ""), window, cx);
        let key_focus = row.key.clone();
        self.kv_list_mut(kind).push(row);
        let last_idx = self.kv_list(kind).len().saturating_sub(1);
        self.kv_scroll(kind)
            .scroll_to_item(last_idx, ScrollStrategy::Bottom);
        key_focus.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn toggle_kv_row(
        &mut self,
        kind: KvKind,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(row) = self.kv_list_mut(kind).iter_mut().find(|r| r.id == id) {
            row.enabled = !row.enabled;
        }
        if kind == KvKind::Params {
            self.sync_url_from_params(window, cx);
        } else {
            cx.notify();
        }
    }

    fn remove_kv_row(
        &mut self,
        kind: KvKind,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.kv_list_mut(kind).retain(|r| r.id != id);
        if kind == KvKind::Params {
            self.sync_url_from_params(window, cx);
        } else {
            cx.notify();
        }
    }

    fn switch_body_mode(&mut self, next: BodyMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.body_mode == next {
            return;
        }
        let prev_text = self.current_body_text(cx);
        self.body_mode = next;
        if matches!(next, BodyMode::Json | BodyMode::Text) {
            self.body_draft.clear();
            self.body_editor = Some(new_body_editor(next, prev_text, window, cx));
        } else {
            self.body_draft = prev_text;
            self.body_editor = None;
        }
        cx.notify();
    }

    fn format_body_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.body_editor else {
            self.show_toast(ToastKind::Info, "请求体为空", cx);
            return;
        };
        let raw = editor.read(cx).text().to_string();
        if raw.trim().is_empty() {
            self.show_toast(ToastKind::Info, "请求体为空", cx);
            return;
        }
        match format_json(&raw, 2) {
            Ok(pretty) => {
                editor.update(cx, |e, cx| e.replace_all(pretty, window, cx));
                self.show_toast(ToastKind::Success, "已格式化 JSON 请求体", cx);
            }
            Err(err) => {
                self.show_toast(
                    ToastKind::Error,
                    format!("JSON 语法错误（第 {} 行）：{}", err.line, err.message),
                    cx,
                );
            }
        }
    }

    fn apply_parsed_request(
        &mut self,
        req: CurlRequest,
        warnings: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.method_menu_open = false;
        self.session.update(cx, CurlSession::clear);
        self.response_folded = false;
        self.response_editor = None;
        self.response_header_fields.clear();
        self.synced_response_key = None;
        self.synced_headers_seq = None;

        self.method = req.method;
        self.suppress_url_sync = true;
        self.url_input
            .update(cx, |s, cx| s.set_value(req.url.clone(), window, cx));
        self.suppress_url_sync = false;

        self.params.clear();
        for row in req.params {
            let ui = self.make_kv_row(KvKind::Params, row, window, cx);
            self.params.push(ui);
        }
        self.headers.clear();
        for row in req.headers {
            let ui = self.make_kv_row(KvKind::Headers, row, window, cx);
            self.headers.push(ui);
        }
        self.form_fields.clear();
        for row in req.form_fields {
            let ui = self.make_kv_row(KvKind::Form, row, window, cx);
            self.form_fields.push(ui);
        }

        self.body_mode = req.body_mode;
        if matches!(req.body_mode, BodyMode::Json | BodyMode::Text) {
            self.body_draft.clear();
            self.body_editor = Some(new_body_editor(req.body_mode, req.body, window, cx));
        } else {
            self.body_draft = req.body;
            self.body_editor = None;
        }
        self.req_tab = default_req_tab_from_fields(self.body_mode, !self.headers.is_empty());
        self.import_warnings = warnings;
        cx.notify();
    }

    fn import_curl_text(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        match parse_curl_command(raw) {
            Ok(parsed) => {
                let warn_count = parsed.warnings.len();
                self.apply_parsed_request(parsed.request, parsed.warnings, window, cx);
                let msg = if warn_count > 0 {
                    format!("已导入 cURL 请求（忽略 {warn_count} 项不支持参数）")
                } else {
                    "已导入 cURL 请求（未自动发送）".into()
                };
                self.show_toast(ToastKind::Success, msg, cx);
            }
            Err(err) => {
                self.show_toast(ToastKind::Error, format!("导入失败：{err}"), cx);
            }
        }
    }

    fn import_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(test))]
        let clip = crate::state::read_text_from_clipboard().ok();
        #[cfg(test)]
        let clip = cx.read_from_clipboard().and_then(|item| item.text());

        let Some(text) = clip.filter(|s| !s.trim().is_empty()) else {
            self.show_toast(ToastKind::Info, "剪贴板中没有文本内容", cx);
            return;
        };
        self.import_curl_text(&text, window, cx);
    }

    fn copy_as_curl(&mut self, cx: &mut Context<Self>) {
        let req = self.snapshot_request(cx);
        if req.url.trim().is_empty() {
            self.show_toast(ToastKind::Info, "请先填写请求 URL", cx);
            return;
        }
        let cmd = to_curl_command(&req);
        self.copy_text(&cmd, "已复制 cURL 命令", cx);
    }

    fn reset_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_parsed_request(CurlRequest::default(), Vec::new(), window, cx);
        self.req_tab = RequestTab::Params;
        self.res_tab = ResponseTab::Body;
        self.focus_input(window, cx);
        self.show_toast(ToastKind::Info, "已重置请求", cx);
    }

    fn send_request(&mut self, cx: &mut Context<Self>) {
        self.method_menu_open = false;
        self.toast.clear();
        let req = self.snapshot_request(cx);
        self.session.update(cx, |s, cx| s.send(req, cx));
    }

    fn cancel_request(&mut self, cx: &mut Context<Self>) {
        self.session.update(cx, CurlSession::cancel);
        self.show_toast(ToastKind::Info, "已取消请求", cx);
    }

    fn copy_text(&mut self, text: &str, ok_msg: &str, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            self.show_toast(ToastKind::Success, ok_msg, cx);
        }
        #[cfg(not(test))]
        {
            match copy_text_to_clipboard(text) {
                Ok(()) => self.show_toast(ToastKind::Success, ok_msg, cx),
                Err(err) => self.show_toast(ToastKind::Error, format!("复制失败：{err}"), cx),
            }
        }
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast.show_timed(kind, msg, cx, |v| &mut v.toast);
    }

    fn toggle_response_fold(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.response_editor.clone() else {
            return;
        };
        if self.response_folded {
            editor.update(cx, |state, cx| state.unfold_all(cx));
            self.response_folded = false;
        } else {
            editor.update(cx, |state, cx| {
                if state.fold_candidates().is_empty() {
                    let text = state.text().to_string();
                    let folds = json_fold_ranges(&text);
                    if !folds.is_empty() {
                        state.apply_highlighter_fold_candidates(folds, cx);
                    }
                }
                let candidates = state.fold_candidates();
                if candidates.is_empty() {
                    return;
                }
                // Identify top-level (depth 1) blocks so folding collapses every nested node
                // while keeping root keys visible; fall back to folding all on flat objects.
                let mut root_starts = Vec::new();
                let mut open_end: Option<usize> = None;
                for c in candidates {
                    if open_end.is_none_or(|end| c.end_line > end) {
                        root_starts.push(c.start_line);
                        open_end = Some(c.end_line);
                    }
                }
                let has_nested = candidates.len() > root_starts.len();
                state.fold_all(cx);
                if has_nested {
                    for root in root_starts {
                        state.set_folded(root, false, cx);
                    }
                }
            });
            self.response_folded = true;
        }
        cx.notify();
    }

    /// Synchronizes readonly response fields strictly on state transitions — zero allocations
    /// during steady-state repaints, and header inputs are constructed lazily on tab switch.
    fn ensure_response_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (is_ready, seq) = {
            let session = self.session.read(cx);
            (
                matches!(session.status, RequestStatus::Ready(_)),
                session.seq,
            )
        };
        if !is_ready {
            if self.synced_response_key.is_some() || self.synced_headers_seq.is_some() {
                self.response_folded = false;
                self.response_editor = None;
                self.response_header_fields.clear();
                self.synced_response_key = None;
                self.synced_headers_seq = None;
            }
            return;
        }

        let body_key = (seq, self.response_pretty);
        let need_body =
            self.res_tab == ResponseTab::Body && self.synced_response_key != Some(body_key);
        let need_headers =
            self.res_tab == ResponseTab::Headers && self.synced_headers_seq != Some(seq);
        if !need_body && !need_headers {
            return;
        }

        let (body_payload, headers_payload) = {
            let session = self.session.read(cx);
            let RequestStatus::Ready(res) = &session.status else {
                return;
            };
            let body_payload = need_body.then(|| match &res.body {
                ResponseBody::Text {
                    raw,
                    pretty_json,
                    language,
                } => {
                    let is_pretty_json = self.response_pretty && pretty_json.is_some();
                    let text = if is_pretty_json {
                        pretty_json.as_deref().unwrap_or(raw.as_str()).to_owned()
                    } else {
                        raw.clone()
                    };
                    (text, language.editor_language(), is_pretty_json)
                }
                ResponseBody::Binary { preview_hex, .. } => (preview_hex.clone(), None, false),
            });
            let headers_payload = need_headers.then(|| res.headers.clone());
            (body_payload, headers_payload)
        };

        if let Some((text, lang, enable_json_folding)) = body_payload {
            self.response_folded = false;
            self.response_editor = Some(new_response_editor(
                text,
                lang,
                enable_json_folding,
                window,
                cx,
            ));
            self.synced_response_key = Some(body_key);
        }
        if let Some(raw_headers) = headers_payload {
            self.response_header_fields = raw_headers
                .into_iter()
                .map(|(k, v)| {
                    let field = cx.new(|cx| InputState::new(window, cx).default_value(v));
                    (SharedString::from(k), field)
                })
                .collect();
            self.synced_headers_seq = Some(seq);
        }
    }

    fn render_kv_editor(
        &self,
        kind: KvKind,
        empty_hint: &'static str,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = self.kv_list(kind).len();
        if count == 0 {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .px(px(SPACE_4))
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(p.text_muted)
                        .child(empty_hint),
                )
                .child(
                    apple_filled_btn(
                        match kind {
                            KvKind::Params => "curl-empty-add-param",
                            KvKind::Headers => "curl-empty-add-header",
                            KvKind::Form => "curl-empty-add-form",
                        },
                        "添加一行",
                        p,
                    )
                    .h(px(26.))
                    .on_click(cx.listener(move |v, _, w, cx| v.add_kv_row(kind, w, cx)))
                    .test_support(),
                );
        }

        let scroll_id = match kind {
            KvKind::Params => "curl-params-scroll",
            KvKind::Headers => "curl-headers-scroll",
            KvKind::Form => "curl-form-scroll",
        };
        let list = uniform_list(
            scroll_id,
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let p = Palette::of(cx);
                let rows = this.kv_list(kind);
                range
                    .filter_map(|idx| {
                        let row = rows.get(idx)?;
                        let row_id = row.id;
                        let enabled = row.enabled;
                        Some(
                            div()
                                .w_full()
                                .h(px(34.))
                                .px(px(SPACE_2))
                                .py(px(3.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .id(("curl-kv-en", row_id))
                                        .test_support()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(16.))
                                        .rounded(px(4.))
                                        .flex_shrink_0()
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(if enabled {
                                            p.brand
                                        } else {
                                            p.border_strong
                                        })
                                        .bg(if enabled { p.brand } else { p.field_bg })
                                        .when(enabled, |el| {
                                            el.child(
                                                Icon::new(LucideIcon::Check)
                                                    .size(px(11.))
                                                    .text_color(rgb(0xFFFFFF)),
                                            )
                                        })
                                        .on_click(cx.listener(move |v, _, w, cx| {
                                            v.toggle_kv_row(kind, row_id, w, cx);
                                        })),
                                )
                                .child(
                                    apple_field_shell(&p)
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(28.))
                                        .px(px(6.))
                                        .flex()
                                        .items_center()
                                        .when(!enabled, |el| el.opacity(0.55))
                                        .child(
                                            Input::new(&row.key)
                                                .xsmall()
                                                .appearance(false)
                                                .font_family(font_mono()),
                                        ),
                                )
                                .child(
                                    apple_field_shell(&p)
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(28.))
                                        .px(px(6.))
                                        .flex()
                                        .items_center()
                                        .when(!enabled, |el| el.opacity(0.55))
                                        .child(
                                            Input::new(&row.value)
                                                .xsmall()
                                                .appearance(false)
                                                .font_family(font_mono()),
                                        ),
                                )
                                .child(
                                    apple_icon_btn(("curl-kv-del", row_id), LucideIcon::X, &p)
                                        .size(px(26.))
                                        .test_support()
                                        .on_click(cx.listener(move |v, _, w, cx| {
                                            v.remove_kv_row(kind, row_id, w, cx);
                                        })),
                                )
                                .into_any_element(),
                        )
                    })
                    .collect::<Vec<AnyElement>>()
            }),
        )
        .flex_1()
        .w_full()
        .h_full()
        .py(px(3.))
        .track_scroll(self.kv_scroll(kind));

        div().flex().flex_col().flex_1().min_h_0().child(list)
    }

    fn render_request_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let param_count = self
            .params
            .iter()
            .filter(|r| r.enabled && !rope_is_blank(r.key.read(cx).text()))
            .count();
        let header_count = self
            .headers
            .iter()
            .filter(|r| r.enabled && !rope_is_blank(r.key.read(cx).text()))
            .count();
        let params_label = if param_count > 0 {
            format!("Params ({param_count})")
        } else {
            "Params".into()
        };
        let headers_label = if header_count > 0 {
            format!("Headers ({header_count})")
        } else {
            "Headers".into()
        };
        let body_label = match self.body_mode {
            BodyMode::None => "Body".to_owned(),
            other => format!("Body · {}", other.label()),
        };

        let tabs = TabBar::new("curl-req-tabs")
            .segmented()
            .xsmall()
            .selected_index(self.req_tab.index())
            .on_click(cx.listener(|v, idx: &usize, _, cx| {
                v.req_tab = RequestTab::from_index(*idx);
                cx.notify();
            }))
            .child(Tab::new().label(params_label))
            .child(Tab::new().label(headers_label))
            .child(Tab::new().label(body_label));

        let right_actions = match self.req_tab {
            RequestTab::Params => div().flex().items_center().child(
                icon_label_btn("curl-add-param", LucideIcon::Plus, "添加", p)
                    .h(px(24.))
                    .on_click(cx.listener(|v, _, w, cx| v.add_kv_row(KvKind::Params, w, cx)))
                    .test_support(),
            ),
            RequestTab::Headers => div().flex().items_center().child(
                icon_label_btn("curl-add-header", LucideIcon::Plus, "添加", p)
                    .h(px(24.))
                    .on_click(cx.listener(|v, _, w, cx| v.add_kv_row(KvKind::Headers, w, cx)))
                    .test_support(),
            ),
            RequestTab::Body => {
                let mut bar = div().flex().items_center().gap(px(4.));
                for mode in BodyMode::ALL {
                    bar = bar.child(
                        apple_pill_chip(
                            ("curl-body-mode", mode as usize),
                            mode.label(),
                            self.body_mode == mode,
                            p,
                        )
                        .h(px(22.))
                        .px(px(8.))
                        .on_click(cx.listener(move |v, _, w, cx| v.switch_body_mode(mode, w, cx)))
                        .test_support(),
                    );
                }
                if self.body_mode == BodyMode::Json {
                    bar = bar.child(
                        apple_ghost_btn("curl-fmt-body", "格式化", p)
                            .h(px(24.))
                            .on_click(cx.listener(|v, _, w, cx| v.format_body_json(w, cx)))
                            .test_support(),
                    );
                } else if self.body_mode == BodyMode::FormUrlEncoded {
                    bar = bar.child(
                        icon_label_btn("curl-add-form", LucideIcon::Plus, "添加", p)
                            .h(px(24.))
                            .on_click(cx.listener(|v, _, w, cx| v.add_kv_row(KvKind::Form, w, cx)))
                            .test_support(),
                    );
                }
                bar
            }
        };

        let editor_bg = rgb(if p.is_dark { 0x111215 } else { 0xFFFFFF });
        let body = match self.req_tab {
            RequestTab::Params => {
                self.render_kv_editor(KvKind::Params, "暂无 Query 参数，将自动与 URL 同步", p, cx)
            }
            RequestTab::Headers => self.render_kv_editor(
                KvKind::Headers,
                "暂无自定义请求头，可添加或粘贴 cURL 导入",
                p,
                cx,
            ),
            RequestTab::Body => match self.body_mode {
                BodyMode::None => div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_size(px(TEXT_SM))
                    .text_color(p.text_muted)
                    .child("当前无请求体，可点击右上角切换至 JSON / Text / Form"),
                BodyMode::Json | BodyMode::Text => {
                    let mut wrap = div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .bg(editor_bg)
                        .pt(px(4.))
                        .px(px(2.));
                    if let Some(editor) = &self.body_editor {
                        wrap = wrap.child(Editor::new(editor).appearance(false).h_full());
                    }
                    wrap
                }
                BodyMode::FormUrlEncoded => self.render_kv_editor(
                    KvKind::Form,
                    "暂无表单字段（application/x-www-form-urlencoded）",
                    p,
                    cx,
                ),
            },
        };

        div().flex().flex_col().size_full().min_h_0().child(
            div()
                .id("curl-req-pane")
                .test_support()
                .flex()
                .flex_col()
                .size_full()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_2))
                        .h(px(34.))
                        .px(px(SPACE_3))
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(div().id("curl-req-tab-wrap").test_support().child(tabs))
                        .child(right_actions),
                )
                .child(div().flex().flex_col().flex_1().min_h_0().child(body)),
        )
    }

    fn render_response_headers(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let count = self.response_header_fields.len();
        if count == 0 {
            return div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_size(px(TEXT_SM))
                .text_color(p.text_muted)
                .child("响应未包含头部字段");
        }

        let list = uniform_list(
            "curl-res-headers-scroll",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                let p = Palette::of(cx);
                range
                    .filter_map(|i| {
                        let (k, field_state) = this.response_header_fields.get(i)?;
                        let field_for_copy = field_state.clone();
                        let field = readonly_line(field_state, "响应头值")
                            .xsmall()
                            .text_size(px(TEXT_SM))
                            .text_color(p.text);
                        Some(
                            div()
                                .w_full()
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .gap(px(SPACE_3))
                                .pl(px(SPACE_3))
                                .pr(px(SPACE_2))
                                .when(i > 0, |el| el.border_t_1().border_color(p.border_subtle))
                                .child(
                                    div()
                                        .w(px(164.))
                                        .flex_shrink_0()
                                        .font_family(font_mono())
                                        .text_size(px(TEXT_XS))
                                        .text_color(p.text_secondary)
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(k.clone()),
                                )
                                .child(
                                    div()
                                        .id(("curl-res-hdr", i))
                                        .test_support()
                                        .flex_1()
                                        .min_w_0()
                                        .child(field),
                                )
                                .child(
                                    apple_icon_btn(("curl-res-hdr-cp", i), LucideIcon::Copy, &p)
                                        .size(px(24.))
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            let val = field_for_copy.read(cx).text().to_string();
                                            view.copy_text(&val, "已复制响应头", cx);
                                        })),
                                )
                                .into_any_element(),
                        )
                    })
                    .collect::<Vec<AnyElement>>()
            }),
        )
        .flex_1()
        .w_full()
        .h_full()
        .track_scroll(&self.res_headers_scroll);

        div().flex().flex_col().flex_1().min_h_0().child(list)
    }

    fn render_response_card(
        &mut self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_response_fields(window, cx);

        let (header_count, has_pretty_json, status_meta, binary_notice) =
            match &self.session.read(cx).status {
                RequestStatus::Ready(res) => {
                    let has_pretty = matches!(
                        &res.body,
                        ResponseBody::Text {
                            pretty_json: Some(_),
                            ..
                        }
                    );
                    let bin = match &res.body {
                        ResponseBody::Binary { content_type, .. } => Some(format!(
                            "二进制响应（{}，{}），仅展示前 512 字节十六进制预览",
                            content_type
                                .as_deref()
                                .unwrap_or("application/octet-stream"),
                            format_bytes(res.size_bytes as u64)
                        )),
                        ResponseBody::Text { .. } => None,
                    };
                    (
                        res.headers.len(),
                        has_pretty,
                        Some((
                            res.status,
                            res.reason.clone(),
                            res.elapsed_ms,
                            res.size_bytes,
                            res.truncated,
                        )),
                        bin,
                    )
                }
                _ => (0, false, None, None),
            };

        let headers_tab_lbl = if header_count > 0 {
            format!("响应头 ({header_count})")
        } else {
            "响应头".into()
        };
        let tabs = TabBar::new("curl-res-tabs")
            .segmented()
            .xsmall()
            .selected_index(self.res_tab.index())
            .on_click(cx.listener(|v, idx: &usize, _, cx| {
                v.res_tab = ResponseTab::from_index(*idx);
                cx.notify();
            }))
            .child(Tab::new().label("响应体"))
            .child(Tab::new().label(headers_tab_lbl));

        let mut meta_bar = div().flex().items_center().gap(px(8.));
        if let Some((code, reason, elapsed_ms, size_bytes, truncated)) = status_meta {
            let (fg, bg) = status_colors(code, p);
            let badge_text = if reason.is_empty() {
                code.to_string()
            } else {
                format!("{code} {reason}")
            };
            meta_bar = meta_bar
                .child(
                    div()
                        .id("curl-status-badge")
                        .test_support()
                        .child(status_badge(badge_text, fg, bg)),
                )
                .child(
                    div()
                        .font_family(font_mono())
                        .text_size(px(TEXT_XS))
                        .text_color(p.text_muted)
                        .child(format!(
                            "{} · {}{}",
                            format_elapsed(elapsed_ms),
                            format_bytes(size_bytes as u64),
                            if truncated { " (已截断)" } else { "" }
                        )),
                );
            if has_pretty_json && self.res_tab == ResponseTab::Body {
                if self.response_pretty {
                    meta_bar = meta_bar.child(
                        with_tip(
                            apple_pill_chip(
                                "curl-fold-toggle",
                                if self.response_folded {
                                    "展开"
                                } else {
                                    "折叠"
                                },
                                self.response_folded,
                                p,
                            )
                            .h(px(22.))
                            .px(px(8.))
                            .on_click(cx.listener(|v, _, _, cx| v.toggle_response_fold(cx))),
                            if self.response_folded {
                                "一键展开全部 JSON 节点"
                            } else {
                                "一键折叠 JSON 嵌套节点（点击行号旁箭头可逐项展开）"
                            },
                        )
                        .test_support(),
                    );
                }
                meta_bar = meta_bar.child(
                    apple_pill_chip(
                        "curl-pretty-toggle",
                        if self.response_pretty {
                            "格式化"
                        } else {
                            "原文"
                        },
                        self.response_pretty,
                        p,
                    )
                    .h(px(22.))
                    .px(px(8.))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.response_pretty = !v.response_pretty;
                        v.response_folded = false;
                        cx.notify();
                    }))
                    .test_support(),
                );
            }
            meta_bar = meta_bar.child(
                icon_label_btn("curl-copy-res", LucideIcon::Copy, "复制", p)
                    .h(px(24.))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let copied = match &v.session.read(cx).status {
                            RequestStatus::Ready(res) => match v.res_tab {
                                ResponseTab::Body => match &res.body {
                                    ResponseBody::Text {
                                        raw, pretty_json, ..
                                    } => Some(if v.response_pretty {
                                        pretty_json.as_deref().unwrap_or(raw.as_str()).to_owned()
                                    } else {
                                        raw.clone()
                                    }),
                                    ResponseBody::Binary { preview_hex, .. } => {
                                        Some(preview_hex.clone())
                                    }
                                },
                                ResponseTab::Headers => Some(
                                    res.headers
                                        .iter()
                                        .map(|(k, val)| format!("{k}: {val}"))
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                ),
                            },
                            _ => None,
                        };
                        if let Some(text) = copied {
                            v.copy_text(&text, "已复制响应内容", cx);
                        }
                    }))
                    .test_support(),
            );
        }

        let editor_bg = rgb(if p.is_dark { 0x111215 } else { 0xFFFFFF });

        let content = match &self.session.read(cx).status {
            RequestStatus::Idle => div(),
            RequestStatus::Loading { host, .. } => div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(Spinner::new())
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(p.text_secondary)
                        .child(format!("正在请求 {host}…")),
                ),
            RequestStatus::Failed(message) => {
                div().p(px(SPACE_3)).child(inline_error(message.clone(), p))
            }
            RequestStatus::Ready(_) => match self.res_tab {
                ResponseTab::Body => {
                    let mut body_wrap = div().flex().flex_col().flex_1().min_h_0();
                    if let Some(notice) = binary_notice {
                        body_wrap = body_wrap.child(
                            div()
                                .px(px(SPACE_3))
                                .py(px(6.))
                                .bg(p.fill_tertiary)
                                .border_b_1()
                                .border_color(p.border_subtle)
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_secondary)
                                .child(notice),
                        );
                    }
                    if let Some(editor) = &self.response_editor {
                        body_wrap = body_wrap.child(
                            div()
                                .id("curl-res-body")
                                .test_support()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .bg(editor_bg)
                                .pt(px(4.))
                                .px(px(2.))
                                .child(
                                    Editor::new(editor)
                                        .aria_label("响应体")
                                        .readonly(true)
                                        .appearance(false)
                                        .h_full(),
                                ),
                        );
                    }
                    body_wrap
                }
                ResponseTab::Headers => self.render_response_headers(p, cx),
            },
        };

        div().flex().flex_col().size_full().min_h_0().child(
            div()
                .id("curl-res-pane")
                .test_support()
                .flex()
                .flex_col()
                .size_full()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_2))
                        .h(px(34.))
                        .px(px(SPACE_3))
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(div().id("curl-res-tab-wrap").test_support().child(tabs))
                        .child(meta_bar),
                )
                .child(div().flex().flex_col().flex_1().min_h_0().child(content)),
        )
    }

    fn clamp_split_h(&self, raw_h: f32) -> f32 {
        let container_h = self.split_container_h.get();
        let max_h = if container_h > SPLIT_MIN_REQ_H + SPLIT_MIN_RES_H + SPLIT_HANDLE_H {
            container_h - SPLIT_MIN_RES_H - SPLIT_HANDLE_H
        } else if container_h > 0.0 {
            SPLIT_MIN_REQ_H
        } else {
            raw_h.max(SPLIT_MIN_REQ_H)
        };
        raw_h.round().clamp(SPLIT_MIN_REQ_H, max_h)
    }

    fn start_split_drag(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let start_req_h = self.clamp_split_h(self.split_req_h);
        self.split_req_h = start_req_h;
        self.split_drag = Some(SplitDrag {
            start_mouse_y: f32::from(ev.position.y),
            start_req_h,
            notified_for_frame: true,
        });
        cx.stop_propagation();
        cx.notify();
    }

    fn on_split_mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.split_drag.is_none() {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.finish_split_drag(cx);
            return;
        }
        let (start_req_h, start_mouse_y) = {
            let drag = self.split_drag.as_ref().unwrap();
            (drag.start_req_h, drag.start_mouse_y)
        };
        let next_h = self.clamp_split_h(start_req_h + (f32::from(ev.position.y) - start_mouse_y));
        if (next_h - self.split_req_h).abs() < 1.0 {
            return;
        }
        self.split_req_h = next_h;
        let drag = self.split_drag.as_mut().unwrap();
        if !drag.notified_for_frame {
            drag.notified_for_frame = true;
            cx.notify();
        }
    }

    fn finish_split_drag(&mut self, cx: &mut Context<Self>) {
        if self.split_drag.take().is_some() {
            cx.notify();
        }
    }

    fn render_method_menu(&self, p: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let top_offset = tool_header_h(self.embedded) + SPACE_3 + 40.0;
        let hover_bg = p.surface_hover;
        div()
            .id("curl-method-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    v.method_menu_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("curl-method-menu")
                    .test_support()
                    .absolute()
                    .top(px(top_offset))
                    .left(px(SPACE_4))
                    .w(px(METHOD_SELECT_WIDTH))
                    .p(px(4.))
                    .rounded(px(8.))
                    .bg(p.surface_raised)
                    .border_1()
                    .border_color(p.border_strong)
                    .shadow(floating_shadow(p))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(HttpMethod::ALL.into_iter().map(|m| {
                        let active = self.method == m;
                        div()
                            .id(("curl-method-opt", m as usize))
                            .test_support()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .bg(if active {
                                p.row_selected_bg
                            } else {
                                Hsla::transparent_black()
                            })
                            .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.method = m;
                                v.method_menu_open = false;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .font_family(font_mono())
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(method_color(m, p))
                                    .child(m.as_str()),
                            )
                            .when(active, |el| {
                                el.child(
                                    Icon::new(LucideIcon::Check)
                                        .size(px(12.))
                                        .text_color(p.brand_text),
                                )
                            })
                    })),
            )
    }
}

fn default_req_tab(req: &CurlRequest) -> RequestTab {
    default_req_tab_from_fields(req.body_mode, !req.headers.is_empty())
}

fn default_req_tab_from_fields(body_mode: BodyMode, has_headers: bool) -> RequestTab {
    if body_mode != BodyMode::None {
        RequestTab::Body
    } else if has_headers {
        RequestTab::Headers
    } else {
        RequestTab::Params
    }
}

impl Render for CurlView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let loading = self.session.read(cx).is_loading();
        let url_focused = self.url_input.read(cx).focus_handle(cx).is_focused(window);
        let mod_key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };

        let method_btn = div()
            .id("curl-method-btn")
            .test_support()
            .flex()
            .items_center()
            .justify_between()
            .w(px(METHOD_SELECT_WIDTH))
            .h(px(36.))
            .px(px(10.))
            .flex_shrink_0()
            .rounded(px(6.))
            .bg(p.surface)
            .border_1()
            .border_color(if self.method_menu_open {
                p.brand
            } else {
                p.border
            })
            .hover({
                let h = p.fill_secondary;
                move |s| s.bg(h)
            })
            .cursor_pointer()
            .on_click(cx.listener(|v, _, _, cx| {
                v.method_menu_open = !v.method_menu_open;
                cx.notify();
            }))
            .child(
                div()
                    .font_family(font_mono())
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(method_color(self.method, &p))
                    .child(self.method.as_str()),
            )
            .child(
                Icon::new(LucideIcon::ChevronDown)
                    .size(px(13.))
                    .text_color(p.text_muted),
            );

        let url_field = apple_field_shell(&p)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h(px(36.))
            .px(px(10.))
            .when(url_focused, |el| el.border_color(p.brand))
            .child(
                Input::new(&self.url_input)
                    .aria_label("请求 URL")
                    .small()
                    .appearance(false)
                    .cleanable(true)
                    .font_family(font_mono()),
            );

        let send_btn: AnyElement = if loading {
            div()
                .id("curl-cancel")
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .w(px(86.))
                .h(px(36.))
                .flex_shrink_0()
                .rounded(px(6.))
                .bg(p.danger_soft)
                .border_1()
                .border_color(p.danger.opacity(0.4))
                .cursor_pointer()
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.danger)
                .on_click(cx.listener(|v, _, _, cx| v.cancel_request(cx)))
                .child(
                    Icon::new(LucideIcon::Square)
                        .size(px(12.))
                        .text_color(p.danger),
                )
                .child("取消")
                .test_support()
                .into_any_element()
        } else {
            with_tip(
                apple_primary_btn("curl-send", "发送", &p)
                    .w(px(86.))
                    .h(px(36.))
                    .flex_shrink_0()
                    .on_click(cx.listener(|v, _, _, cx| v.send_request(cx))),
                format!("发送请求 ({mod_key}+Enter)"),
            )
            .test_support()
            .into_any_element()
        };

        let show_response = !matches!(self.session.read(cx).status, RequestStatus::Idle);
        if let Some(drag) = self.split_drag.as_mut() {
            drag.notified_for_frame = false;
        }
        let dragging_split = self.split_drag.is_some();
        let request_card = self.render_request_card(&p, cx);
        let split_card = if show_response {
            let response_card = self.render_response_card(&p, window, cx);
            let req_h = self.clamp_split_h(self.split_req_h);
            let container_h = Rc::clone(&self.split_container_h);
            let divider_line = if dragging_split { p.brand } else { p.border };
            let pill_bg = if dragging_split {
                p.brand
            } else {
                p.text_muted
            };
            let handle_hover = p.surface_hover;
            surface_card(&p)
                .p_0()
                .overflow_hidden()
                .flex_1()
                .min_h_0()
                .on_prepaint(move |bounds, _, _| {
                    container_h.set(f32::from(bounds.size.height));
                })
                .child(
                    div()
                        .w_full()
                        .h(px(req_h))
                        .min_h(px(SPLIT_MIN_REQ_H))
                        .flex_shrink(1.0)
                        .overflow_hidden()
                        .child(request_card),
                )
                .child(
                    div()
                        .id("curl-split-handle")
                        .test_support()
                        .group("curl-split-handle")
                        .relative()
                        .w_full()
                        .h(px(SPLIT_HANDLE_H))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_row_resize()
                        .when(!dragging_split, |el| el.hover(move |s| s.bg(handle_hover)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                this.start_split_drag(ev, cx);
                            }),
                        )
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .h(px(1.))
                                .bg(divider_line),
                        )
                        .child(
                            div()
                                .h(px(3.))
                                .w(px(if dragging_split { 48. } else { 32. }))
                                .rounded_full()
                                .bg(pill_bg)
                                .opacity(if dragging_split { 0.9 } else { 0.28 })
                                .when(!dragging_split, |el| {
                                    el.group_hover("curl-split-handle", |s| {
                                        s.w(px(40.)).opacity(0.65)
                                    })
                                }),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h(px(SPLIT_MIN_RES_H))
                        .overflow_hidden()
                        .child(response_card),
                )
        } else {
            self.ensure_response_fields(window, cx);
            surface_card(&p)
                .p_0()
                .overflow_hidden()
                .flex_1()
                .min_h_0()
                .child(request_card)
        };

        let split_view = cx.entity().downgrade();
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .when(show_response, |el| {
                // Window-wide listeners keep drag tracking smooth even if the pointer moves
                // outside CurlView or over the occluding drag-capture overlay.
                let view = split_view;
                el.child(div().absolute().size_0().child(canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let view_move = view.clone();
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
                            if !phase.bubble() {
                                return;
                            }
                            if let Some(entity) = view_move.upgrade() {
                                if entity.read(cx).split_drag.is_none() {
                                    return;
                                }
                                entity.update(cx, |this, cx| this.on_split_mouse_move(ev, cx));
                            }
                        });
                        let view_up = view.clone();
                        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _window, cx| {
                            if !phase.bubble() || ev.button != MouseButton::Left {
                                return;
                            }
                            if let Some(entity) = view_up.upgrade() {
                                if entity.read(cx).split_drag.is_none() {
                                    return;
                                }
                                entity.update(cx, |this, cx| this.finish_split_drag(cx));
                            }
                        });
                    },
                )))
            })
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                let url = this.url_input.read(cx);
                if url.is_composing() || !url.focus_handle(cx).is_focused(window) {
                    return;
                }
                #[cfg(not(test))]
                let clip = crate::state::read_text_from_clipboard().ok();
                #[cfg(test)]
                let clip = cx.read_from_clipboard().and_then(|item| item.text());

                if let Some(text) = clip
                    && is_curl_command(&text)
                {
                    this.import_curl_text(&text, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, cx| {
                if this.is_composing(cx) {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                if key == "escape" && this.method_menu_open {
                    this.method_menu_open = false;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if ev.keystroke.modifiers.secondary(cx) && key == "enter" {
                    if !this.session.read(cx).is_loading() {
                        this.send_request(cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .text_size(px(TEXT_MD + 0.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("cURL 请求"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .occlude()
                            .child(
                                with_tip(
                                    icon_label_btn(
                                        "curl-import",
                                        LucideIcon::ClipboardPaste,
                                        "导入 cURL",
                                        &p,
                                    ),
                                    "从剪贴板解析 curl 命令并填充表单",
                                )
                                .test_support()
                                .on_click(
                                    cx.listener(|v, _, w, cx| v.import_from_clipboard(w, cx)),
                                ),
                            )
                            .child(
                                with_tip(
                                    icon_label_btn("curl-copy", LucideIcon::Copy, "复制 cURL", &p),
                                    "将当前请求导出为 curl 命令",
                                )
                                .test_support()
                                .on_click(cx.listener(|v, _, _, cx| v.copy_as_curl(cx))),
                            )
                            .child(
                                with_tip(
                                    apple_icon_btn("curl-reset", LucideIcon::Trash, &p),
                                    "重置请求",
                                )
                                .test_support()
                                .on_click(cx.listener(|v, _, w, cx| v.reset_all(w, cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(px(SPACE_4))
                    .py(px(SPACE_3))
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .flex_shrink_0()
                            .child(method_btn)
                            .child(url_field)
                            .child(send_btn),
                    )
                    .when(!self.import_warnings.is_empty(), |el| {
                        let summary = self.import_warnings.join("；");
                        el.child(
                            div()
                                .id("curl-import-warn")
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_2))
                                .px(px(SPACE_3))
                                .py(px(5.))
                                .flex_shrink_0()
                                .rounded(px(6.))
                                .bg(p.warning_soft)
                                .text_size(px(TEXT_2XS + 0.5))
                                .text_color(p.warning)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(summary),
                                )
                                .child(
                                    apple_icon_btn("curl-warn-close", LucideIcon::X, &p)
                                        .size(px(20.))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.import_warnings.clear();
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .child(split_card),
            )
            .when(dragging_split, |el| {
                // Lock the vertical resize cursor and block hit-testing on underlying
                // Editors/Inputs/TabBars while dragging.
                el.child(
                    div()
                        .id("curl-split-drag-capture")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor_row_resize(),
                )
            })
            .when(self.method_menu_open, |el| {
                el.child(self.render_method_menu(&p, cx))
            })
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(t, 58.0, &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{
        CurlSession, CurlView, MAX_HIGHLIGHT_BYTES, MAX_HTML_HIGHLIGHT_BYTES,
        MAX_SOFT_WRAP_LINE_BYTES, RequestStatus, RequestTab, ResponseTab,
        effective_editor_language, json_fold_ranges, should_soft_wrap,
    };
    use crate::ui_tests::{
        TestAppOptions, app, app_with, check_readonly_at, check_readonly_result, render,
    };
    use gpui_kit::{AppContext, ClipboardItem, point, px, size, test::TestWindowExt};
    use std::sync::atomic::AtomicBool;
    use suntools_tools::curl_tool::{
        BodyMode, CurlRequest, CurlResponse, HttpMethod, KeyValueRow, ResponseBody,
        ResponseLanguage,
    };

    fn mock_ok_exec(req: &CurlRequest, _cancel: &AtomicBool) -> Result<CurlResponse, String> {
        let raw = format!(
            "{{\"method\":\"{}\",\"url\":\"{}\",\"headers\":{}}}",
            req.method.as_str(),
            req.effective_url(),
            req.headers.len()
        );
        let pretty = suntools_plugin::json::format_json(&raw, 2).ok();
        Ok(CurlResponse {
            status: 200,
            reason: "OK".into(),
            version: "HTTP/1.1".into(),
            final_url: req.effective_url(),
            elapsed_ms: 42,
            size_bytes: raw.len(),
            truncated: false,
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("x-mock-id".into(), "suntools-42".into()),
            ],
            body: ResponseBody::Text {
                raw,
                pretty_json: pretty,
                language: ResponseLanguage::Json,
            },
        })
    }

    #[test]
    fn paste_curl_populates_form_without_auto_sending_and_exports_cleanly() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            let session = cx.new(|_| CurlSession::new(mock_ok_exec));
            CurlView::build(
                CurlRequest::default(),
                Vec::new(),
                RequestTab::Params,
                ResponseTab::Body,
                true,
                session,
                true,
                w,
                cx,
            )
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        let pasted = "curl -X POST 'https://api.example.com/v1/items?page=1' -H 'X-Token: abc' --data-raw '{\"ok\":true}'";
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(pasted.into())));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            let v = view.read(cx);
            assert_eq!(v.method, HttpMethod::Post);
            assert_eq!(
                v.url_input.read(cx).value().as_str(),
                "https://api.example.com/v1/items?page=1"
            );
            assert_eq!(v.params.len(), 1);
            assert_eq!(v.headers.len(), 1);
            assert_eq!(v.body_mode, BodyMode::Json);
            // Must never auto-send on paste.
            assert!(matches!(v.session.read(cx).status, RequestStatus::Idle));
            w.click("curl-copy", cx);
            let exported = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
            assert!(exported.contains("-X POST"));
            assert!(exported.contains("X-Token: abc"));
        });
    }

    #[test]
    fn send_displays_readonly_highlighted_response_headers_and_detach_preserves_state() {
        let mut app = app_with(TestAppOptions {
            theme: suntools_core::ThemeMode::Light,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, |w, cx| {
            let session = cx.new(|_| CurlSession::new(mock_ok_exec));
            CurlView::build(
                CurlRequest {
                    method: HttpMethod::Get,
                    url: "https://api.example.com/v1/ping?a=1".into(),
                    params: vec![KeyValueRow::new("a", "1")],
                    headers: vec![KeyValueRow::new("Accept", "application/json")],
                    ..Default::default()
                },
                Vec::new(),
                RequestTab::Params,
                ResponseTab::Body,
                true,
                session,
                true,
                w,
                cx,
            )
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click("curl-send", cx);
        });
        cx.run_until_parked();

        let (body_bounds, expected_body) = cx.update(|w, cx| {
            w.render_frame(cx);
            let v = view.read(cx);
            assert!(matches!(v.session.read(cx).status, RequestStatus::Ready(_)));
            // Header inputs are created lazily only after opening the Headers tab.
            assert!(v.response_header_fields.is_empty());
            let editor = v.response_editor.as_ref().unwrap();
            let editor_id = editor.entity_id();
            let text = editor.read(cx).text().to_string();
            assert!(text.contains("\"method\": \"GET\""));
            assert!(w.find("curl-status-badge").bounds().size.width > px(10.));
            w.render_frame(cx);
            assert_eq!(
                view.read(cx).response_editor.as_ref().unwrap().entity_id(),
                editor_id
            );
            (w.find("curl-res-body").bounds(), text)
        });
        // Start drag past the line-number gutter on line 2 (`  "method": "GET",`) inside the readonly Editor.
        check_readonly_at(
            cx,
            body_bounds.origin + point(px(72.), px(38.)),
            &expected_body,
        );

        // Toggle raw view and switch to Headers tab.
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click("curl-pretty-toggle", cx);
            w.render_frame(cx);
            let v = view.read(cx);
            assert!(!v.response_pretty);
            assert!(
                !v.response_editor
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .text()
                    .to_string()
                    .contains('\n')
            );
        });

        let hdr_bounds = cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.res_tab = ResponseTab::Headers;
                cx.notify();
            });
            w.render_frame(cx);
            w.find(("curl-res-hdr", 1usize)).bounds()
        });
        check_readonly_result(cx, hdr_bounds, "suntools-42");

        // Detach transfers the exact live CurlSession and draft.
        let (build, session_id) = cx.update(|_, cx| {
            let v = view.read(cx);
            (v.detach(cx), v.session.entity_id())
        });
        let (shell, cx) = render(&mut app, |w, cx| {
            crate::views::DetachedToolShell::new(build, w, cx)
        });
        cx.update(|_, cx| {
            let detached = shell
                .read(cx)
                .inner
                .clone()
                .downcast::<CurlView>()
                .ok()
                .unwrap();
            let v = detached.read(cx);
            assert!(!v.embedded);
            assert_eq!(v.session.entity_id(), session_id);
            assert_eq!(
                v.url_input.read(cx).value().as_str(),
                "https://api.example.com/v1/ping?a=1"
            );
            assert!(matches!(v.session.read(cx).status, RequestStatus::Ready(_)));
        });
    }

    #[test]
    fn url_and_params_stay_in_sync_in_place_and_invalid_url_fails_locally() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            let session = cx.new(|_| CurlSession::new(mock_ok_exec));
            CurlView::build(
                CurlRequest {
                    url: "https://api.example.com/v1/search?q=rust".into(),
                    params: vec![KeyValueRow::new("q", "rust")],
                    ..Default::default()
                },
                Vec::new(),
                RequestTab::Params,
                ResponseTab::Body,
                true,
                session,
                true,
                w,
                cx,
            )
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        let orig_param_key_entity = cx.update(|_, cx| view.read(cx).params[0].key.entity_id());
        // Move cursor to end so typing edits the query value in place without recreating entities.
        cx.simulate_keystrokes("end");
        cx.simulate_input("2024");
        cx.update(|w, cx| {
            w.render_frame(cx);
            let v = view.read(cx);
            assert_eq!(v.params[0].key.entity_id(), orig_param_key_entity);
            assert_eq!(v.params[0].value.read(cx).text().to_string(), "rust2024");

            let row_id = v.params[0].id;
            w.click(("curl-kv-en", row_id), cx);
            assert_eq!(
                view.read(cx).url_input.read(cx).value().as_str(),
                "https://api.example.com/v1/search"
            );
            w.render_frame(cx);
            w.click(("curl-kv-en", row_id), cx);
            assert_eq!(
                view.read(cx).url_input.read(cx).value().as_str(),
                "https://api.example.com/v1/search?q=rust2024"
            );
            // Invalid scheme fails synchronously without dialing.
            view.update(cx, |v, cx| {
                v.url_input
                    .update(cx, |s, cx| s.set_value("file:///etc/passwd", w, cx));
                v.send_request(cx);
            });
            assert!(matches!(
                view.read(cx).session.read(cx).status,
                RequestStatus::Failed(_)
            ));
        });
    }

    #[test]
    fn large_response_guards_disable_expensive_highlighting_and_wrapping() {
        assert!(should_soft_wrap("{\n  \"ok\": true\n}"));
        assert!(!should_soft_wrap(&"a".repeat(MAX_SOFT_WRAP_LINE_BYTES + 1)));
        assert_eq!(effective_editor_language("{}", Some("json")), Some("json"));
        assert_eq!(
            effective_editor_language(&"a".repeat(MAX_HIGHLIGHT_BYTES + 1), Some("json")),
            None
        );
        assert_eq!(
            effective_editor_language(&"a".repeat(MAX_HTML_HIGHLIGHT_BYTES + 1), Some("html")),
            None
        );
    }

    #[test]
    fn request_and_response_split_resizes_vertically() {
        let mut app = app();
        let (_view, cx) = render(&mut app, |w, cx| {
            let session = cx.new(|_| CurlSession::new(mock_ok_exec));
            CurlView::build(
                CurlRequest {
                    url: "https://api.example.com/v1/items".into(),
                    ..Default::default()
                },
                Vec::new(),
                RequestTab::Params,
                ResponseTab::Body,
                true,
                session,
                false,
                w,
                cx,
            )
        });
        cx.simulate_resize(size(px(1020.), px(680.)));
        // Before sending, response pane is hidden and request pane fills the available height.
        let full_req_height = cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("curl-res-pane").is_none());
            let h = w.find("curl-req-pane").bounds().size.height;
            assert!(h > px(500.), "expected full-height request pane, got {h:?}");
            w.click("curl-send", cx);
            h
        });
        cx.run_until_parked();
        let (before_req, before_res, divider_pt) = cx.update(|w, cx| {
            w.render_frame(cx);
            let req = w.find("curl-req-pane").bounds();
            let res = w.find("curl-res-pane").bounds();
            let handle = w.find("curl-split-handle").bounds();
            assert!(req.size.height < full_req_height - px(150.));
            (req.size.height, res.size.height, handle.center())
        });
        let step1 = divider_pt + point(px(0.), px(60.));
        let step2 = divider_pt + point(px(0.), px(130.));
        cx.simulate_mouse_down(divider_pt, gpui_kit::MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(step1, Some(gpui_kit::MouseButton::Left), Default::default());
        cx.run_until_parked();
        let mid_req = cx.update(|w, _| w.find("curl-req-pane").bounds().size.height);
        assert!(
            mid_req > before_req + px(35.),
            "mid-drag step1 must repaint live without waiting for mouse up: {mid_req:?} vs {before_req:?}"
        );
        cx.simulate_mouse_move(step2, Some(gpui_kit::MouseButton::Left), Default::default());
        cx.run_until_parked();
        let mid_req2 = cx.update(|w, _| w.find("curl-req-pane").bounds().size.height);
        assert!(
            mid_req2 > mid_req + px(40.),
            "mid-drag step2 must keep tracking smoothly: {mid_req2:?} vs {mid_req:?}"
        );
        cx.simulate_mouse_up(step2, gpui_kit::MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.update(|w, _| {
            let after_req = w.find("curl-req-pane").bounds().size.height;
            let after_res = w.find("curl-res-pane").bounds().size.height;
            assert!(
                after_req > before_req + px(100.),
                "drag did not grow request pane: {after_req:?} vs {before_req:?}"
            );
            assert!(
                after_res < before_res - px(100.),
                "drag did not shrink response pane: {after_res:?} vs {before_res:?}"
            );
        });
        // Shrinking the window after dragging the top pane tall must still keep both panes >= min.
        cx.simulate_resize(size(px(1020.), px(420.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let req_h = w.find("curl-req-pane").bounds().size.height;
            let res_h = w.find("curl-res-pane").bounds().size.height;
            assert!(
                req_h >= px(108.),
                "request pane shrunk below min: {req_h:?}"
            );
            assert!(
                res_h >= px(120.),
                "response pane shrunk below min: {res_h:?}"
            );
        });
    }

    #[test]
    fn json_response_one_click_fold_and_unfold() {
        let nested = "{\n  \"code\": 0,\n  \"data\": {\n    \"list\": [\n      {\n        \"id\": 1,\n        \"note\": \"{\\n}\"\n      }\n    ]\n  }\n}";
        let folds = json_fold_ranges(nested);
        assert_eq!(folds.len(), 4);
        assert_eq!((folds[0].start_line, folds[0].end_line), (0, 10));
        assert_eq!((folds[1].start_line, folds[1].end_line), (2, 9));
        assert_eq!((folds[2].start_line, folds[2].end_line), (3, 8));
        assert_eq!((folds[3].start_line, folds[3].end_line), (4, 7));

        fn mock_nested_json(
            req: &CurlRequest,
            _cancel: &AtomicBool,
        ) -> Result<CurlResponse, String> {
            let raw =
                r#"{"code":0,"data":{"list":[{"id":1,"name":"Alice"},{"id":2,"name":"Bob"}]}}"#
                    .to_owned();
            let pretty = suntools_plugin::json::format_json(&raw, 2).ok();
            Ok(CurlResponse {
                status: 200,
                reason: "OK".into(),
                version: "HTTP/1.1".into(),
                final_url: req.effective_url(),
                elapsed_ms: 12,
                size_bytes: raw.len(),
                truncated: false,
                headers: vec![("content-type".into(), "application/json".into())],
                body: ResponseBody::Text {
                    raw,
                    pretty_json: pretty,
                    language: ResponseLanguage::Json,
                },
            })
        }

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            let session = cx.new(|_| CurlSession::new(mock_nested_json));
            CurlView::build(
                CurlRequest {
                    url: "https://api.example.com/v1/nested".into(),
                    ..Default::default()
                },
                Vec::new(),
                RequestTab::Params,
                ResponseTab::Body,
                true,
                session,
                false,
                w,
                cx,
            )
        });
        cx.simulate_resize(size(px(1020.), px(680.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click("curl-send", cx);
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(!view.read(cx).response_folded);
            assert!(
                !view
                    .read(cx)
                    .response_editor
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .fold_candidates()
                    .is_empty()
            );
            // Click "折叠" -> toggles into folded state while preserving full text for copy.
            w.click("curl-fold-toggle", cx);
            w.render_frame(cx);
            assert!(view.read(cx).response_folded);
            // Click "展开" -> unfolds all nodes.
            w.click("curl-fold-toggle", cx);
            w.render_frame(cx);
            assert!(!view.read(cx).response_folded);
            // Switching to raw single-line mode hides the fold toggle.
            w.click("curl-pretty-toggle", cx);
            w.render_frame(cx);
            assert!(w.try_find("curl-fold-toggle").is_none());
        });
    }

    #[test]
    fn method_dropdown_toggles_open_and_close_and_matches_button_width() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            let session = cx.new(|_| CurlSession::new(mock_ok_exec));
            CurlView::build(
                CurlRequest::default(),
                Vec::new(),
                RequestTab::Params,
                ResponseTab::Body,
                true,
                session,
                true,
                w,
                cx,
            )
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        let btn_bounds = cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(!view.read(cx).method_menu_open);
            w.find("curl-method-btn").bounds()
        });
        // First click opens the dropdown menu.
        cx.simulate_click(btn_bounds.center(), Default::default());
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(view.read(cx).method_menu_open);
            let menu_bounds = w.find("curl-method-menu").bounds();
            assert_eq!(menu_bounds.size.width, btn_bounds.size.width);
            assert_eq!(menu_bounds.left(), btn_bounds.left());
        });
        // Second click on the same button closes the dropdown without immediately reopening it.
        cx.simulate_click(btn_bounds.center(), Default::default());
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(!view.read(cx).method_menu_open);
            assert!(w.try_find("curl-method-menu").is_none());
        });
        // Re-open and pick POST option.
        cx.simulate_click(btn_bounds.center(), Default::default());
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(view.read(cx).method_menu_open);
            w.click(("curl-method-opt", HttpMethod::Post as usize), cx);
            w.render_frame(cx);
            assert!(!view.read(cx).method_menu_open);
            assert_eq!(view.read(cx).method, HttpMethod::Post);
        });
    }
}
