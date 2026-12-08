//! Kiểu dữ liệu trạng thái UI dùng chung giữa `src/app/` và `src/ui/` (GPUI).

use serde_json::Value;

use crate::api;

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    pub hz: u32,
    pub model: String,
    pub scale: i32,
    pub full_hz_unlocked: bool,
}

impl Default for DisplayInfo {
    fn default() -> Self {
        Self {
            hz: 120,
            model: String::new(),
            scale: 1,
            full_hz_unlocked: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PendingAttachment {
    pub path: String,
    pub name: String,
    pub preview_url: String,
    pub is_image: bool,
}

/// Tập thuộc tính định dạng ký tự dùng cho từng vùng chọn (`RichSpan`) hoặc kiểu đang gõ.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichTextStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// `None` = mặc định (14px), `Some(13)` = Chữ nhỏ (`f_13`), `Some(18)` = Chữ lớn (`f_18`).
    pub font_size: Option<u8>,
    /// Mã hex không dấu `#` (vd `"db342e"`, `"f27806"`, `"f7b503"`, `"15a85f"`).
    pub color: Option<String>,
}

impl RichTextStyle {
    pub fn is_empty(&self) -> bool {
        !self.bold
            && !self.italic
            && !self.underline
            && !self.strike
            && self.font_size.is_none()
            && self.color.as_deref().unwrap_or("").is_empty()
    }

    pub fn to_zalo_token_string(&self) -> String {
        let mut tokens = Vec::new();
        if self.bold {
            tokens.push("b".to_string());
        }
        if self.italic {
            tokens.push("i".to_string());
        }
        if self.underline {
            tokens.push("u".to_string());
        }
        if self.strike {
            tokens.push("s".to_string());
        }
        if let Some(sz) = self.font_size {
            tokens.push(format!("f_{sz}"));
        }
        if let Some(hex) = self.color.as_deref().filter(|s| !s.is_empty()) {
            tokens.push(format!("c_{hex}"));
        }
        tokens.join(",")
    }
}

/// Một vùng định dạng liên tục trên `draft` theo byte offset UTF-8 (`start < end`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RichSpan {
    pub start: usize,
    pub end: usize,
    pub style: RichTextStyle,
}

/// Thao tác định dạng áp lên vùng đang bôi đen (hoặc kiểu sắp gõ nếu không bôi đen).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FmtOp {
    ToggleBold,
    ToggleItalic,
    ToggleUnderline,
    ToggleStrike,
    ToggleFontSize(u8),
    SetColor(Option<String>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerFmt {
    /// Kiểu đang bật cho ký tự MỚI gõ tiếp tại con trỏ (khi không bôi đen vùng chọn).
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// `None` = mặc định (14px), `Some(13)` = Chữ nhỏ (`f_13`), `Some(18)` = Chữ lớn (`f_18`).
    pub font_size: Option<u8>,
    /// Mã hex không dấu `#` (vd `"db342e"`, `"f27806"`, `"f7b503"`, `"15a85f"`).
    pub color: Option<String>,
    /// Danh sách cho dòng hiện tại: `None`, `Some(1)` = dấu chấm (`lst_1`), `Some(2)` = đánh số (`lst_2`).
    pub list_mode: Option<u8>,
    /// Các vùng định dạng độc lập trên văn bản (tăng dần, không chồng chéo, đã hợp nhất liền kề).
    pub spans: Vec<RichSpan>,
    /// Danh sách độc lập từng dòng (`line_idx` 0-based -> `1` = `lst_1` bullet, `2` = `lst_2` numbered).
    pub line_lists: std::collections::BTreeMap<usize, u8>,
}

fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Gỡ tiền tố danh sách trực quan (`• ` hoặc `1. ` / `2. `) ở đầu dòng.
fn strip_visual_list_prefix(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix("• ") {
        return rest;
    }
    let bytes = line.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0 && digits + 1 < bytes.len() && bytes[digits] == b'.' && bytes[digits + 1] == b' ' {
        return &line[digits + 2..];
    }
    line
}

impl ComposerFmt {
    pub fn typing_style(&self) -> RichTextStyle {
        RichTextStyle {
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            strike: self.strike,
            font_size: self.font_size,
            color: self.color.clone().filter(|c| !c.is_empty()),
        }
    }

    pub fn has_any(&self) -> bool {
        !self.spans.is_empty()
            || !self.line_lists.is_empty()
            || self.bold
            || self.italic
            || self.underline
            || self.strike
            || self.font_size.is_some()
            || self.color.as_deref().is_some_and(|c| !c.is_empty())
            || self.list_mode.is_some()
    }

    /// Có bất kỳ vùng chữ hoặc dòng nào trong `draft` đang mang định dạng hay không.
    pub fn has_rich_content(&self) -> bool {
        !self.spans.is_empty() || !self.line_lists.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Xoá riêng spans + line_lists khi gửi xong hoặc xoá trắng ô soạn tin.
    pub fn clear_content(&mut self) {
        self.spans.clear();
        self.line_lists.clear();
        self.list_mode = None;
    }

    fn normalize_spans(&mut self, text_len: usize) {
        let mut cleaned: Vec<RichSpan> = self
            .spans
            .drain(..)
            .filter_map(|mut sp| {
                sp.start = sp.start.min(text_len);
                sp.end = sp.end.min(text_len);
                if sp.start < sp.end && !sp.style.is_empty() {
                    Some(sp)
                } else {
                    None
                }
            })
            .collect();
        cleaned.sort_by_key(|s| (s.start, s.end));
        let mut merged: Vec<RichSpan> = Vec::with_capacity(cleaned.len());
        for sp in cleaned {
            if let Some(last) = merged.last_mut() {
                if last.end == sp.start && last.style == sp.style {
                    last.end = sp.end;
                    continue;
                }
            }
            merged.push(sp);
        }
        self.spans = merged;
    }

    /// Kiểm tra toàn bộ `[start..end)` có đang thoả mãn một predicate định dạng không.
    fn range_fully_matches(
        &self,
        start: usize,
        end: usize,
        pred: impl Fn(&RichTextStyle) -> bool,
    ) -> bool {
        if start >= end {
            return false;
        }
        let mut covered = start;
        for sp in &self.spans {
            if sp.end <= covered {
                continue;
            }
            if sp.start > covered {
                return false;
            }
            if !pred(&sp.style) {
                return false;
            }
            covered = sp.end.min(end);
            if covered >= end {
                return true;
            }
        }
        covered >= end
    }

    /// Áp thao tác định dạng:
    /// - Nếu đang bôi đen (`start < end`): CHỈ áp lên `[start..end)`, giữ nguyên phần chữ còn lại.
    /// - Nếu không bôi đen (`start == end`): chỉ bật/tắt kiểu cho các ký tự SẮP gõ tiếp.
    pub fn apply_op_to_range(&mut self, text: &str, range: std::ops::Range<usize>, op: FmtOp) {
        let start = clamp_char_boundary(text, range.start.min(range.end));
        let end = clamp_char_boundary(text, range.start.max(range.end));

        if start == end {
            match op {
                FmtOp::ToggleBold => self.bold = !self.bold,
                FmtOp::ToggleItalic => self.italic = !self.italic,
                FmtOp::ToggleUnderline => self.underline = !self.underline,
                FmtOp::ToggleStrike => self.strike = !self.strike,
                FmtOp::ToggleFontSize(sz) => {
                    self.font_size = if self.font_size == Some(sz) {
                        None
                    } else {
                        Some(sz)
                    };
                }
                FmtOp::SetColor(c) => {
                    self.color = c.filter(|s| !s.is_empty());
                }
            }
            return;
        }

        // Xác định giá trị đích (toggle dựa trên trạng thái bao phủ toàn bộ vùng chọn).
        enum ResolvedOp {
            Bold(bool),
            Italic(bool),
            Underline(bool),
            Strike(bool),
            FontSize(Option<u8>),
            Color(Option<String>),
        }
        let resolved = match op {
            FmtOp::ToggleBold => {
                let on = !self.range_fully_matches(start, end, |s| s.bold);
                self.bold = on;
                ResolvedOp::Bold(on)
            }
            FmtOp::ToggleItalic => {
                let on = !self.range_fully_matches(start, end, |s| s.italic);
                self.italic = on;
                ResolvedOp::Italic(on)
            }
            FmtOp::ToggleUnderline => {
                let on = !self.range_fully_matches(start, end, |s| s.underline);
                self.underline = on;
                ResolvedOp::Underline(on)
            }
            FmtOp::ToggleStrike => {
                let on = !self.range_fully_matches(start, end, |s| s.strike);
                self.strike = on;
                ResolvedOp::Strike(on)
            }
            FmtOp::ToggleFontSize(sz) => {
                let next = if self.range_fully_matches(start, end, |s| s.font_size == Some(sz)) {
                    None
                } else {
                    Some(sz)
                };
                self.font_size = next;
                ResolvedOp::FontSize(next)
            }
            FmtOp::SetColor(c) => {
                let next = c.filter(|s| !s.is_empty());
                self.color = next.clone();
                ResolvedOp::Color(next)
            }
        };

        let apply_resolved = |st: &mut RichTextStyle| match &resolved {
            ResolvedOp::Bold(v) => st.bold = *v,
            ResolvedOp::Italic(v) => st.italic = *v,
            ResolvedOp::Underline(v) => st.underline = *v,
            ResolvedOp::Strike(v) => st.strike = *v,
            ResolvedOp::FontSize(v) => st.font_size = *v,
            ResolvedOp::Color(v) => st.color = v.clone(),
        };

        // Chia tách các span hiện hữu tại ranh giới [start, end) và điền kín các khoảng trống bên trong.
        let old_spans = std::mem::take(&mut self.spans);
        let mut out: Vec<RichSpan> = Vec::with_capacity(old_spans.len() + 3);
        let mut cursor = start;

        for sp in old_spans {
            if sp.end <= start {
                out.push(sp);
                continue;
            }
            if sp.start >= end {
                if cursor < end {
                    let mut st = RichTextStyle::default();
                    apply_resolved(&mut st);
                    if !st.is_empty() {
                        out.push(RichSpan {
                            start: cursor,
                            end,
                            style: st,
                        });
                    }
                    cursor = end;
                }
                out.push(sp);
                continue;
            }
            // Phần bên trái ngoài vùng chọn
            if sp.start < start {
                out.push(RichSpan {
                    start: sp.start,
                    end: start,
                    style: sp.style.clone(),
                });
            }
            let ov_start = sp.start.max(start);
            let ov_end = sp.end.min(end);
            // Khoảng chưa định dạng trước `ov_start` bên trong vùng chọn
            if cursor < ov_start {
                let mut st = RichTextStyle::default();
                apply_resolved(&mut st);
                if !st.is_empty() {
                    out.push(RichSpan {
                        start: cursor,
                        end: ov_start,
                        style: st,
                    });
                }
            }
            // Phần chồng lấn bên trong vùng chọn
            if ov_start < ov_end {
                let mut st = sp.style.clone();
                apply_resolved(&mut st);
                if !st.is_empty() {
                    out.push(RichSpan {
                        start: ov_start,
                        end: ov_end,
                        style: st,
                    });
                }
                cursor = ov_end;
            }
            // Phần bên phải ngoài vùng chọn
            if sp.end > end {
                out.push(RichSpan {
                    start: end,
                    end: sp.end,
                    style: sp.style,
                });
            }
        }
        if cursor < end {
            let mut st = RichTextStyle::default();
            apply_resolved(&mut st);
            if !st.is_empty() {
                out.push(RichSpan {
                    start: cursor,
                    end,
                    style: st,
                });
            }
        }

        self.spans = out;
        self.normalize_spans(text.len());
    }

    fn lines_for_range(text: &str, range: std::ops::Range<usize>) -> (usize, usize) {
        let start = clamp_char_boundary(text, range.start.min(range.end));
        let end = clamp_char_boundary(text, range.start.max(range.end));
        let start_line = text[..start].bytes().filter(|&b| b == b'\n').count();
        let end_eff = if end > start && text.as_bytes().get(end - 1) == Some(&b'\n') {
            end - 1
        } else {
            end
        };
        let end_line = text[..end_eff].bytes().filter(|&b| b == b'\n').count();
        (start_line, end_line)
    }

    /// Bật/tắt danh sách (`1` = bullet `lst_1`, `2` = numbered `lst_2`) CHỈ trên các dòng thuộc `range`.
    pub fn toggle_line_list(&mut self, text: &str, range: std::ops::Range<usize>, mode: u8) {
        let (l0, l1) = Self::lines_for_range(text, range);
        let all_on = (l0..=l1).all(|l| self.line_lists.get(&l) == Some(&mode));
        if all_on {
            for l in l0..=l1 {
                self.line_lists.remove(&l);
            }
            self.list_mode = None;
        } else {
            for l in l0..=l1 {
                self.line_lists.insert(l, mode);
            }
            self.list_mode = Some(mode);
        }
    }

    /// Xoá định dạng: nếu đang bôi đen thì chỉ xoá trên vùng chọn + các dòng tương ứng;
    /// nếu không bôi đen thì xoá toàn bộ định dạng.
    pub fn clear_range_or_all(&mut self, text: &str, range: std::ops::Range<usize>) {
        let start = clamp_char_boundary(text, range.start.min(range.end));
        let end = clamp_char_boundary(text, range.start.max(range.end));
        if start == end {
            self.clear();
            return;
        }
        let old_spans = std::mem::take(&mut self.spans);
        let mut out = Vec::with_capacity(old_spans.len());
        for sp in old_spans {
            if sp.end <= start || sp.start >= end {
                out.push(sp);
            } else {
                if sp.start < start {
                    out.push(RichSpan {
                        start: sp.start,
                        end: start,
                        style: sp.style.clone(),
                    });
                }
                if sp.end > end {
                    out.push(RichSpan {
                        start: end,
                        end: sp.end,
                        style: sp.style,
                    });
                }
            }
        }
        self.spans = out;
        self.normalize_spans(text.len());
        let (l0, l1) = Self::lines_for_range(text, start..end);
        for l in l0..=l1 {
            self.line_lists.remove(&l);
        }
        self.bold = false;
        self.italic = false;
        self.underline = false;
        self.strike = false;
        self.font_size = None;
        self.color = None;
        self.list_mode = None;
    }

    /// Cập nhật toàn bộ `spans` & `line_lists` khi văn bản thay đổi từ `old_text` sang `new_text`:
    /// - Dời offset của các span hiện có chính xác theo diff UTF-8 char-boundary.
    /// - Áp `typing_style()` CHỈ lên đoạn chữ vừa gõ mới.
    pub fn sync_text_edit(&mut self, old_text: &str, new_text: &str) {
        if old_text == new_text {
            return;
        }
        if new_text.is_empty() {
            self.clear_content();
            return;
        }

        // Tìm tiền tố chung theo ranh giới ký tự UTF-8.
        let mut prefix = 0usize;
        for (a, b) in old_text.chars().zip(new_text.chars()) {
            if a == b {
                prefix += a.len_utf8();
            } else {
                break;
            }
        }
        // Tìm hậu tố chung không chồng lấn với tiền tố.
        let old_rem = &old_text[prefix..];
        let new_rem = &new_text[prefix..];
        let mut suffix = 0usize;
        for (a, b) in old_rem.chars().rev().zip(new_rem.chars().rev()) {
            if a == b {
                suffix += a.len_utf8();
            } else {
                break;
            }
        }

        let old_start = prefix;
        let old_end = old_text.len() - suffix;
        let new_start = prefix;
        let new_end = new_text.len() - suffix;
        let delta = (new_end as isize) - (old_end as isize);

        // 1. Dời/cắt các span hiện có.
        let old_spans = std::mem::take(&mut self.spans);
        let mut next_spans: Vec<RichSpan> = Vec::with_capacity(old_spans.len() + 1);
        for sp in old_spans {
            if sp.end <= old_start {
                next_spans.push(sp);
            } else if sp.start >= old_end {
                let ns = (sp.start as isize + delta).max(0) as usize;
                let ne = (sp.end as isize + delta).max(ns as isize) as usize;
                if ns < ne {
                    next_spans.push(RichSpan {
                        start: ns,
                        end: ne,
                        style: sp.style,
                    });
                }
            } else {
                if sp.start < old_start {
                    next_spans.push(RichSpan {
                        start: sp.start,
                        end: old_start,
                        style: sp.style.clone(),
                    });
                }
                if sp.end > old_end {
                    let ne = (sp.end as isize + delta).max(new_end as isize) as usize;
                    if new_end < ne {
                        next_spans.push(RichSpan {
                            start: new_end,
                            end: ne,
                            style: sp.style,
                        });
                    }
                }
            }
        }

        // 2. Áp kiểu đang gõ CHỈ cho đoạn văn bản mới chèn.
        if new_end > new_start {
            let tstyle = self.typing_style();
            if !tstyle.is_empty() {
                next_spans.push(RichSpan {
                    start: new_start,
                    end: new_end,
                    style: tstyle,
                });
            }
        }
        self.spans = next_spans;
        self.normalize_spans(new_text.len());

        // 3. Dời chỉ số dòng trong `line_lists` khi thêm/xoá ký tự xuống dòng `\n`.
        let start_line = old_text[..old_start].bytes().filter(|&b| b == b'\n').count();
        let old_nl = old_text[old_start..old_end]
            .bytes()
            .filter(|&b| b == b'\n')
            .count();
        let new_nl = new_text[new_start..new_end]
            .bytes()
            .filter(|&b| b == b'\n')
            .count();
        if old_nl != new_nl {
            let line_delta = (new_nl as isize) - (old_nl as isize);
            let old_lists = std::mem::take(&mut self.line_lists);
            let mut next_lists = std::collections::BTreeMap::new();
            let start_mode = old_lists.get(&start_line).copied();
            for (l, mode) in old_lists {
                if l <= start_line {
                    next_lists.insert(l, mode);
                } else if l > start_line + old_nl {
                    let nl = (l as isize + line_delta).max(0) as usize;
                    next_lists.insert(nl, mode);
                }
            }
            // Nhấn Enter trong một dòng danh sách → dòng mới kế tiếp kế thừa danh sách đó.
            if old_nl == 0 && new_nl > 0 {
                if let Some(m) = start_mode {
                    for k in 1..=new_nl {
                        next_lists.insert(start_line + k, m);
                    }
                }
            }
            self.line_lists = next_lists;
        }
        // Dọn các chỉ số dòng vượt quá tổng số dòng hiện có.
        let total_lines = new_text.split('\n').count();
        self.line_lists.retain(|&l, _| l < total_lines);
    }

    /// Trả về trạng thái định dạng hiển thị trên thanh công cụ tại vùng chọn / con trỏ hiện tại.
    pub fn active_style_for_range(
        &self,
        text: &str,
        range: std::ops::Range<usize>,
    ) -> (RichTextStyle, Option<u8>) {
        let start = clamp_char_boundary(text, range.start.min(range.end));
        let end = clamp_char_boundary(text, range.start.max(range.end));
        let (l0, l1) = Self::lines_for_range(text, start..end);
        let list_mode = if l0 == l1 {
            self.line_lists.get(&l0).copied()
        } else {
            let first = self.line_lists.get(&l0).copied();
            if first.is_some() && (l0..=l1).all(|l| self.line_lists.get(&l).copied() == first) {
                first
            } else {
                None
            }
        };

        if start == end {
            return (self.typing_style(), list_mode);
        }

        let bold = self.range_fully_matches(start, end, |s| s.bold);
        let italic = self.range_fully_matches(start, end, |s| s.italic);
        let underline = self.range_fully_matches(start, end, |s| s.underline);
        let strike = self.range_fully_matches(start, end, |s| s.strike);
        let first_style = self
            .spans
            .iter()
            .find(|sp| sp.start <= start && sp.end > start)
            .map(|sp| &sp.style);
        let font_size = first_style
            .and_then(|s| s.font_size)
            .filter(|&sz| self.range_fully_matches(start, end, |s| s.font_size == Some(sz)));
        let color = first_style
            .and_then(|s| s.color.clone())
            .filter(|c| self.range_fully_matches(start, end, |s| s.color.as_deref() == Some(c.as_str())));

        (
            RichTextStyle {
                bold,
                italic,
                underline,
                strike,
                font_size,
                color,
            },
            list_mode,
        )
    }

    /// Tách một đoạn dòng `[line_start..line_end)` thành các phân đoạn liên tiếp kèm `RichTextStyle`
    /// để render xem trước trực tiếp (WYSIWYG) trong composer.
    pub fn line_segments<'a>(
        &self,
        text: &'a str,
        line_start: usize,
        line_end: usize,
    ) -> Vec<(&'a str, RichTextStyle)> {
        if line_start >= line_end || line_end > text.len() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cursor = line_start;
        for sp in &self.spans {
            if sp.end <= line_start {
                continue;
            }
            if sp.start >= line_end {
                break;
            }
            let s = sp.start.max(line_start);
            let e = sp.end.min(line_end);
            if cursor < s {
                let cs = clamp_char_boundary(text, cursor);
                let ce = clamp_char_boundary(text, s);
                if cs < ce {
                    out.push((&text[cs..ce], RichTextStyle::default()));
                }
            }
            if s < e {
                let cs = clamp_char_boundary(text, s);
                let ce = clamp_char_boundary(text, e);
                if cs < ce {
                    out.push((&text[cs..ce], sp.style.clone()));
                }
                cursor = e;
            }
        }
        if cursor < line_end {
            let cs = clamp_char_boundary(text, cursor);
            let ce = clamp_char_boundary(text, line_end);
            if cs < ce {
                out.push((&text[cs..ce], RichTextStyle::default()));
            }
        }
        out
    }

    /// Bật/tắt danh sách trực tiếp trên chuỗi văn bản (`• ` cho `lst_1`, `1. ` cho `lst_2`)
    /// CHỈ ở các dòng thuộc `range`, đồng thời cập nhật `spans` và `line_lists`.
    /// Trả về `(new_text, new_selection)` để cập nhật ngay vào `EditorState`.
    pub fn toggle_line_list_in_text(
        &mut self,
        text: &str,
        range: std::ops::Range<usize>,
        mode: u8,
    ) -> (String, std::ops::Range<usize>) {
        let (l0, l1) = Self::lines_for_range(text, range.clone());
        let all_on = (l0..=l1).all(|l| self.line_lists.get(&l) == Some(&mode));

        let lines: Vec<&str> = text.split('\n').collect();
        let mut out = String::with_capacity(text.len() + 16);
        let mut num_idx = 0usize;
        let mut new_sel_start = range.start;
        let mut new_sel_end = range.end;
        let mut old_off = 0usize;

        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
                old_off += 1;
            }
            let line_start = old_off;
            let stripped = strip_visual_list_prefix(line);
            let stripped_bytes = line.len() - stripped.len();

            let target_mode = if i >= l0 && i <= l1 {
                if all_on {
                    self.line_lists.remove(&i);
                    None
                } else {
                    self.line_lists.insert(i, mode);
                    Some(mode)
                }
            } else {
                self.line_lists.get(&i).copied()
            };

            if target_mode == Some(2) {
                num_idx += 1;
            } else {
                num_idx = 0;
            }

            let new_prefix = match target_mode {
                Some(1) => "• ".to_string(),
                Some(2) => format!("{num_idx}. "),
                _ => String::new(),
            };

            let delta = (new_prefix.len() as isize) - (stripped_bytes as isize);
            if line_start <= range.start {
                new_sel_start = (new_sel_start as isize + delta).max(0) as usize;
            }
            if line_start <= range.end {
                new_sel_end = (new_sel_end as isize + delta).max(0) as usize;
            }

            out.push_str(&new_prefix);
            out.push_str(stripped);
            old_off += line.len();
        }

        self.list_mode = if all_on { None } else { Some(mode) };
        self.sync_text_edit(text, &out);
        let clamped_s = clamp_char_boundary(&out, new_sel_start);
        let clamped_e = clamp_char_boundary(&out, new_sel_end.max(clamped_s));
        (out, clamped_s..clamped_e)
    }

    /// Biên dịch chuỗi nhập liệu có thể chứa tiền tố danh sách trực quan (`• ` / `1. `)
    /// thành `(clean_text, styles_json)` chuẩn Zalo RTF (`lst_1` / `lst_2` + per-span styles).
    pub fn compile_for_send(&self, raw: &str) -> (String, Option<Value>) {
        if self.line_lists.is_empty() {
            return (raw.to_string(), self.to_zalo_styles_json(raw));
        }
        // Gỡ tiền tố trực quan `• ` / `N. ` ở những dòng đang đánh dấu trong `line_lists`
        // và dời chính xác byte offset cho từng `RichSpan`.
        let mut clean = String::with_capacity(raw.len());
        let mut removals: Vec<(usize, usize)> = Vec::new();
        let mut old_off = 0usize;
        for (i, line) in raw.split('\n').enumerate() {
            if i > 0 {
                clean.push('\n');
                old_off += 1;
            }
            if self.line_lists.contains_key(&i) {
                let stripped = strip_visual_list_prefix(line);
                let rem_len = line.len() - stripped.len();
                if rem_len > 0 {
                    removals.push((old_off, old_off + rem_len));
                }
                clean.push_str(stripped);
            } else {
                clean.push_str(line);
            }
            old_off += line.len();
        }

        let map_pos = |pos: usize| -> usize {
            let mut shift = 0usize;
            for &(rs, re) in &removals {
                if pos >= re {
                    shift += re - rs;
                } else if pos > rs {
                    shift += pos - rs;
                }
            }
            pos.saturating_sub(shift)
        };

        let mut adjusted = self.clone();
        adjusted.spans = self
            .spans
            .iter()
            .filter_map(|sp| {
                let ns = map_pos(sp.start);
                let ne = map_pos(sp.end);
                if ns < ne {
                    Some(RichSpan {
                        start: ns,
                        end: ne,
                        style: sp.style.clone(),
                    })
                } else {
                    None
                }
            })
            .collect();
        adjusted.normalize_spans(clean.len());
        let styles = adjusted.to_zalo_styles_json(&clean);
        (clean, styles)
    }

    /// Sinh mảng Zalo `styles[]` chuẩn UTF-16 theo từng vùng chọn (`spans`) và từng dòng (`line_lists`).
    pub fn to_zalo_styles_json(&self, text: &str) -> Option<Value> {
        if text.is_empty() {
            return None;
        }
        let mut styles = Vec::new();

        for sp in &self.spans {
            let s = clamp_char_boundary(text, sp.start);
            let e = clamp_char_boundary(text, sp.end);
            if s >= e {
                continue;
            }
            let tok = sp.style.to_zalo_token_string();
            if tok.is_empty() {
                continue;
            }
            let u16_start = text[..s].encode_utf16().count();
            let u16_len = text[s..e].encode_utf16().count();
            if u16_len > 0 {
                styles.push(serde_json::json!({
                    "start": u16_start,
                    "len": u16_len,
                    "st": tok,
                }));
            }
        }

        if !self.line_lists.is_empty() {
            let mut off = 0usize;
            for (line_idx, line) in text.split('\n').enumerate() {
                let l16 = line.encode_utf16().count();
                if l16 > 0 {
                    if let Some(&lm) = self.line_lists.get(&line_idx) {
                        styles.push(serde_json::json!({
                            "start": off,
                            "len": l16,
                            "st": format!("lst_{lm}"),
                        }));
                    }
                }
                off += l16 + 1;
            }
        }

        if styles.is_empty() {
            None
        } else {
            Some(Value::Array(styles))
        }
    }
}

#[cfg(test)]
mod composer_fmt_tests {
    use super::*;

    #[test]
    fn per_selection_colors_and_styles_do_not_overwrite_other_words() {
        let mut fmt = ComposerFmt::default();
        let text = "Xin chào Việt Nam";
        // Bôi đen "Xin" (0..3) -> màu đỏ
        fmt.apply_op_to_range(text, 0..3, FmtOp::SetColor(Some("db342e".into())));
        // Bôi đen "Việt" -> in đậm + màu xanh
        let v_start = text.find("Việt").unwrap();
        let v_end = v_start + "Việt".len();
        fmt.apply_op_to_range(text, v_start..v_end, FmtOp::ToggleBold);
        fmt.apply_op_to_range(text, v_start..v_end, FmtOp::SetColor(Some("15a85f".into())));

        let val = fmt.to_zalo_styles_json(text).expect("styles json");
        let arr = val.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["start"], 0);
        assert_eq!(arr[0]["len"], 3);
        assert_eq!(arr[0]["st"], "c_db342e");
        // "Xin chào " có 9 UTF-16 code units, "Việt" có 4 UTF-16 code units
        assert_eq!(arr[1]["start"], 9);
        assert_eq!(arr[1]["len"], 4);
        assert_eq!(arr[1]["st"], "b,c_15a85f");
    }

    #[test]
    fn typing_style_only_applies_to_newly_typed_text_and_per_line_lists_are_independent() {
        let mut fmt = ComposerFmt::default();
        // Gõ "Dòng 1" không định dạng
        fmt.sync_text_edit("", "Dòng 1");
        assert!(fmt.to_zalo_styles_json("Dòng 1").is_none());

        // Bật in đậm khi KHÔNG bôi đen -> không được đổi màu/đậm "Dòng 1"
        fmt.apply_op_to_range("Dòng 1", 7..7, FmtOp::ToggleBold);
        assert!(fmt.to_zalo_styles_json("Dòng 1").is_none());

        // Gõ tiếp "\nDòng 2" -> chỉ "\nDòng 2" mới in đậm
        fmt.sync_text_edit("Dòng 1", "Dòng 1\nDòng 2");
        let d2_start = "Dòng 1\n".len();
        // Dòng 1 bullet (`lst_1`), Dòng 2 đánh số (`lst_2`)
        fmt.toggle_line_list("Dòng 1\nDòng 2", 0..0, 1);
        fmt.toggle_line_list("Dòng 1\nDòng 2", d2_start..d2_start, 2);

        let val = fmt.to_zalo_styles_json("Dòng 1\nDòng 2").unwrap();
        let arr = val.as_array().unwrap();
        assert!(arr.iter().any(|s| s["start"] == 0 && s["len"] == 6 && s["st"] == "lst_1"));
        assert!(arr.iter().any(|s| s["start"] == 7 && s["len"] == 6 && s["st"] == "lst_2"));
        assert!(arr.iter().any(|s| s["start"] == 6 && s["len"] == 7 && s["st"] == "b"));
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyncProgress {
    pub running: bool,
    pub done: bool,
    pub phase: String,
    pub status: String,
    pub status_code: i64,
    pub conversations: u64,
    pub round_done: u64,
    pub round_total: u64,
    pub messages: u64,
    pub percent: u8,
    pub error: Option<String>,
}

impl SyncProgress {
    pub fn from_value(v: &Value) -> Self {
        Self {
            running: v.get("running").and_then(|x| x.as_bool()).unwrap_or(false),
            done: v.get("done").and_then(|x| x.as_bool()).unwrap_or(false),
            phase: v
                .get("phase")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            status: v
                .get("status")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            status_code: v.get("status_code").and_then(|x| x.as_i64()).unwrap_or(0),
            conversations: v.get("conversations").and_then(|x| x.as_u64()).unwrap_or(0),
            round_done: v.get("round_done").and_then(|x| x.as_u64()).unwrap_or(0),
            round_total: v.get("round_total").and_then(|x| x.as_u64()).unwrap_or(0),
            messages: v.get("messages").and_then(|x| x.as_u64()).unwrap_or(0),
            percent: v
                .get("percent")
                .and_then(|x| x.as_u64())
                .unwrap_or(0)
                .min(100) as u8,
            error: v
                .get("error")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SideCtxTarget {
    Poll {
        poll: api::PollInfo,
        ts: i64,
    },
    Reminder {
        id: String,
        title: String,
        ts: i64,
        creator: String,
    },
    Pinned {
        id: String,
        msg_id: String,
        cli_id: String,
        ts: i64,
        sender: String,
        title: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SideCtxMenu {
    pub target: SideCtxTarget,
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct MsgPreviewModalState {
    pub title: String,
    pub sender: String,
    pub body: String,
    pub url: String,
    pub ts: i64,
    pub hint: String,
    pub restore_item: Option<api::HiddenMsgItem>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ReminderDetailState {
    pub id: String,
    pub title: String,
    pub creator: String,
    pub created_ts: i64,
    pub due_text: String,
    pub due_ts: i64,
    pub repeat_label: String,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct CallUi {
    pub call_id: u64,
    pub peer_uid: String,
    pub name: String,
    pub avatar: String,
    pub state: String,
    pub video: bool,
    pub cam_on: bool,
    pub peer_cam_on: bool,
    pub peer_muted: bool,
    pub muted: bool,
    pub speaker_off: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub error: String,
    pub started_ms: i64,
    pub has_remote_video: bool,
    pub video_w: u32,
    pub video_h: u32,
    pub is_portrait: bool,
    pub portrait_streak: u8,
    pub has_local_video: bool,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct GroupMemberUi {
    pub id: String,
    pub name: String,
    pub avatar: String,
    pub muted: bool,
    pub video: bool,
    pub call_state: i64,
    pub me: bool,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct GroupUi {
    pub call_id: String,
    pub conv_id: String,
    pub host_id: String,
    pub name: String,
    pub avatar: String,
    pub state: String,
    pub video: bool,
    pub muted: bool,
    pub speaker_off: bool,
    pub cam_on: bool,
    pub sharing_screen: bool,
    pub started_ms: i64,
    pub error: String,
    pub members: Vec<GroupMemberUi>,
    pub speaking: Vec<u32>,
    pub has_media: bool,
    pub count: i64,
    pub minimized: bool,
    pub maximized: bool,
}

impl GroupUi {
    pub fn incoming(&self) -> bool {
        self.state == "incoming"
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct IncomingPopupState {
    pub call_id: String,
    pub peer_uid: String,
    pub name: String,
    pub avatar: String,
    pub video: bool,
    pub is_group: bool,
    pub quick_replies: Vec<String>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub enum ActiveCallSnapshot {
    #[default]
    None,
    OneToOne(CallUi),
    Group(GroupUi),
}

impl ActiveCallSnapshot {
    pub fn is_active(&self) -> bool {
        match self {
            Self::None => false,
            Self::OneToOne(c) => c.state != "incoming" && c.state != "incoming-ended",
            Self::Group(g) => g.state != "incoming" && g.state != "incoming-ended",
        }
    }

    pub fn is_ended(&self) -> bool {
        match self {
            Self::None => true,
            Self::OneToOne(c) => c.state == "ended" || c.state == "incoming-ended",
            Self::Group(g) => g.state == "ended" || g.state == "incoming-ended",
        }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct MsgDetailState {
    pub idx: usize,
    pub loading: bool,
    pub entries: Vec<api::MsgStatusEntry>,
    pub error: Option<String>,
}

pub fn is_video_media_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    let path = low.split('?').next().unwrap_or(&low);
    low.contains("video-stal")
        || low.contains(".dlmd.me/")
        || low.contains("zalo-video")
        || path.ends_with(".mp4")
        || path.ends_with(".mov")
        || path.ends_with(".webm")
        || path.ends_with(".mkv")
        || path.ends_with(".m4v")
}

pub fn photo_is_video(kind: &str) -> bool {
    let k = kind.to_ascii_lowercase();
    k.contains("video") || k == "mp4" || k == "mov"
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct LightboxItem {
    pub url: String,
    pub thumb: String,
    pub video: bool,
    pub thread_id: String,
    pub msg_id: String,
    pub cli_id: String,
}

impl LightboxItem {
    pub fn photo(url: String) -> Self {
        let video = is_video_media_url(&url);
        Self {
            thumb: if video { String::new() } else { url.clone() },
            url,
            video,
            thread_id: String::new(),
            msg_id: String::new(),
            cli_id: String::new(),
        }
    }

    pub fn media(url: String, thumb: String, video: bool) -> Self {
        let is_vid = video || is_video_media_url(&url);
        let safe_thumb = if !thumb.is_empty() && !is_video_media_url(&thumb) {
            thumb
        } else if !is_vid {
            url.clone()
        } else {
            String::new()
        };
        Self {
            url,
            thumb: safe_thumb,
            video: is_vid,
            thread_id: String::new(),
            msg_id: String::new(),
            cli_id: String::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct LightboxState {
    pub items: Vec<LightboxItem>,
    pub index: usize,
}

impl LightboxState {
    pub fn current(&self) -> Option<&LightboxItem> {
        self.items.get(self.index)
    }

    pub fn clamp_index(&self, i: usize) -> usize {
        i.min(self.items.len().saturating_sub(1))
    }
}

/// Sự kiện mức ứng dụng phát từ `AppStore` để các cửa sổ/view phản ứng (resize, focus, scroll, mở cửa sổ phụ).
#[derive(Clone, Debug)]
pub enum AppEvent {
    StateChanged,
    ScrollChatBottom,
    ScrollChatToIndex(usize),
    ScrollSidebarTop,
    LoggedInChanged(bool),
    FocusMainWindow,
    QuitApp,
    SyncIncomingCallWindow(Option<IncomingPopupState>),
    SyncActiveCallWindow(ActiveCallSnapshot),
    MediaCacheUpdated(String),
    ComposerInsertText(String),
    ComposerSetDraft(String),
}
