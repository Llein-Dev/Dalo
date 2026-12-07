//! Ô soạn tin: textarea id="draft" (điểm focus cho reply/search), auto-grow
//! thủ công đo bằng scrollHeight (WebKitGTK < 2.4x không hỗ trợ `field-sizing`),
//! hỗ trợ thanh định dạng văn bản giàu kiểu Zalo PC (`Aa`: đậm, nghiêng, gạch chân,
//! gạch ngang, cỡ chữ, màu chữ, danh sách dấu chấm/đánh số, chèn ký hiệu nhanh).

use dioxus::prelude::*;
use serde_json::{json, Value};

use crate::i18n::t;
use crate::ui::common::{Avatar, Icon};
use crate::ui::picker::Picker;
use crate::Ui;

/// Chiều cao dòng cơ bản và trần tự động giãn (px) — khớp token CSS.
const DRAFT_MIN: i32 = 32;
const DRAFT_MAX: i32 = 158;

/// Trạng thái định dạng văn bản đang bật trong thanh công cụ `Aa` của khung chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerFmt {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// `None` = mặc định, `Some(18)` = Lớn, `Some(22)` = Tiêu đề.
    pub font_size: Option<u8>,
    /// Mã hex không dấu `#` (vd `"db342e"`, `"f27806"`, `"15a85f"`, `"0068ff"`).
    pub color: Option<String>,
}

impl ComposerFmt {
    pub fn has_any(&self) -> bool {
        self.bold
            || self.italic
            || self.underline
            || self.strike
            || self.font_size.is_some()
            || self.color.is_some()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn base_tokens(&self) -> Vec<String> {
        let mut t = Vec::new();
        if self.bold {
            t.push("b".to_string());
        }
        if self.italic {
            t.push("i".to_string());
        }
        if self.underline {
            t.push("u".to_string());
        }
        if self.strike {
            t.push("s".to_string());
        }
        if let Some(sz) = self.font_size {
            t.push(format!("f_{sz}"));
        }
        if let Some(hex) = self.color.as_deref().filter(|s| !s.is_empty()) {
            t.push(format!("c_{hex}"));
        }
        t
    }
}

const FMT_COLORS: &[(&str, &str, &str, &str)] = &[
    ("", "Mặc định", "Default", "var(--text)"),
    ("db342e", "Đỏ", "Red", "#db342e"),
    ("f27806", "Cam", "Orange", "#f27806"),
    ("f7b503", "Vàng", "Yellow", "#f7b503"),
    ("15a85f", "Xanh lá", "Green", "#15a85f"),
];

const QUICK_SYMBOLS: &[&str] = &["•", "➤", "✔", "✘", "★", "⚡", "📌", "→", "👉", "✅", "⚠️", "🔥"];

/// Bộ điều khiển trình soạn WYSIWYG `contenteditable` (`#rich-draft`) cho chế độ `Aa`:
/// - Hỗ trợ bôi đen đổi từng từ / từng cụm (đậm, nghiêng, gạch chân, gạch ngang, màu chữ, cỡ chữ)
/// - Hỗ trợ định dạng danh sách (`lst_1`, `lst_2`) từng dòng độc lập
/// - Không làm nhảy con trỏ khi gõ, giữ selection khi bấm nút trên thanh công cụ
/// - Serialize chuẩn toạ độ UTF-16 `styles[]` khớp 1:1 với Zalo PC & Mobile (`ver: 0`).
const RICH_EDITOR_JS: &str = r#"
(() => {
  if (window.__zlxRich) return;
  const ZWSP = '\u200B';
  const EMPTY_FMT = () => ({ b: false, i: false, u: false, s: false, c: '', f: 0 });

  function el() { return document.getElementById('rich-draft'); }

  function applySpanCss(span, fmt) {
    span.className = 'rf';
    span.removeAttribute('data-b');
    span.removeAttribute('data-i');
    span.removeAttribute('data-u');
    span.removeAttribute('data-s');
    span.removeAttribute('data-c');
    span.removeAttribute('data-f');
    const css = [];
    if (fmt.b) { span.dataset.b = '1'; css.push('font-weight:700'); }
    if (fmt.i) { span.dataset.i = '1'; css.push('font-style:italic'); }
    const dec = [];
    if (fmt.u) { span.dataset.u = '1'; dec.push('underline'); }
    if (fmt.s) { span.dataset.s = '1'; dec.push('line-through'); }
    if (dec.length) css.push('text-decoration:' + dec.join(' '));
    if (fmt.c) { span.dataset.c = fmt.c; css.push('color:#' + fmt.c); }
    if (fmt.f) { span.dataset.f = String(fmt.f); css.push('font-size:' + fmt.f + 'px'); }
    span.style.cssText = css.join(';');
  }

  function fmtHasAny(f) {
    return !!(f.b || f.i || f.u || f.s || f.c || f.f);
  }

  function readFmtFromNode(node, root) {
    const f = EMPTY_FMT();
    let cur = node && node.nodeType === 3 ? node.parentNode : node;
    while (cur && cur !== root) {
      if (cur.nodeType === 1) {
        const tag = cur.tagName;
        if (cur.dataset && cur.dataset.b === '1' || tag === 'B' || tag === 'STRONG') f.b = true;
        if (cur.dataset && cur.dataset.i === '1' || tag === 'I' || tag === 'EM') f.i = true;
        if (cur.dataset && cur.dataset.u === '1' || tag === 'U') f.u = true;
        if (cur.dataset && cur.dataset.s === '1' || tag === 'S' || tag === 'STRIKE' || tag === 'DEL') f.s = true;
        if (!f.c && cur.dataset && cur.dataset.c) f.c = cur.dataset.c;
        if (!f.f && cur.dataset && cur.dataset.f) f.f = parseInt(cur.dataset.f, 10) || 0;
      }
      cur = cur.parentNode;
    }
    return f;
  }

  function fmtTokens(f) {
    const t = [];
    if (f.b) t.push('b');
    if (f.i) t.push('i');
    if (f.u) t.push('u');
    if (f.s) t.push('s');
    if (f.f) t.push('f_' + f.f);
    if (f.c) t.push('c_' + f.c);
    return t.join(',');
  }

  function ensureLines(root) {
    if (!root) return;
    if (!root.firstChild) {
      const d = document.createElement('div');
      d.appendChild(document.createElement('br'));
      root.appendChild(d);
      return;
    }
    // Bọc các node mức gốc (text/span/br) vào <div> dòng để quản lý danh sách từng dòng sạch sẽ.
    let child = root.firstChild;
    while (child) {
      const next = child.nextSibling;
      if (child.nodeType === 3 || (child.nodeType === 1 && child.tagName !== 'DIV' && child.tagName !== 'P')) {
        const d = document.createElement('div');
        root.insertBefore(d, child);
        let cur = child;
        while (cur && (cur.nodeType === 3 || (cur.nodeType === 1 && cur.tagName !== 'DIV' && cur.tagName !== 'P'))) {
          const n2 = cur.nextSibling;
          if (cur.nodeType === 1 && cur.tagName === 'BR') {
            if (!d.firstChild) d.appendChild(cur);
            else cur.remove();
            cur = n2;
            break;
          }
          d.appendChild(cur);
          cur = n2;
        }
        if (!d.firstChild) d.appendChild(document.createElement('br'));
        child = cur;
      } else {
        child = next;
      }
    }
  }

  function lineOf(node, root) {
    let cur = node && node.nodeType === 3 ? node.parentNode : node;
    while (cur && cur.parentNode && cur.parentNode !== root) {
      cur = cur.parentNode;
    }
    return cur && cur.parentNode === root ? cur : null;
  }

  function getSelectionRange(root) {
    const sel = window.getSelection();
    if (!sel || sel.rangeCount === 0) return null;
    const r = sel.getRangeAt(0);
    if (!root.contains(r.commonAncestorContainer)) return null;
    return r;
  }

  function collectTextNodesInRange(root, range) {
    const list = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, null);
    let n;
    while ((n = walker.nextNode())) {
      if (!n.nodeValue || n.nodeValue === '') continue;
      if (range.intersectsNode(n)) list.push(n);
    }
    return list;
  }

  function updateEmptyAttr(root) {
    if (!root) return;
    const txt = (root.innerText || '').replace(/\u200B/g, '').replace(/\n/g, '');
    if (txt.length === 0) root.setAttribute('data-empty', '1');
    else root.removeAttribute('data-empty');
  }

  const api = {
    typingFmt: EMPTY_FMT(),

    init(initialText, sendOnEnter) {
      const root = el();
      if (!root) return;
      root.innerHTML = '';
      const lines = (initialText || '').split('\n');
      for (const ln of lines) {
        const d = document.createElement('div');
        if (ln.length > 0) d.appendChild(document.createTextNode(ln));
        else d.appendChild(document.createElement('br'));
        root.appendChild(d);
      }
      this.typingFmt = EMPTY_FMT();
      this.__sendOnEnter = sendOnEnter !== false;
      updateEmptyAttr(root);
      // Đồng bộ draft + Enter qua probe thuần (native listener), không phụ thuộc
      // event synthetic Dioxus trên contenteditable: đây là nguồn sync CHÍNH để
      // nút Gửi đổi đúng khi có nội dung và Enter gửi tin (pattern scroll-probe).
      if (!root.__zlxProbeBound) {
        root.__zlxProbeBound = true;
        const push = (val) => {
          const p = document.getElementById('rich-probe');
          if (!p) return;
          p.value = val;
          p.dispatchEvent(new Event('input', { bubbles: true }));
        };
        this.__push = push;
        root.addEventListener('input', () => push(JSON.stringify(this.serialize())));
        root.addEventListener('keydown', (e) => {
          if (e.key !== 'Enter' || e.isComposing) return;
          // Ctrl/Cmd+Enter luôn gửi; Enter thường gửi khi send_on_enter bật.
          if (e.ctrlKey || e.metaKey) {
            e.preventDefault();
            push('__send__');
            return;
          }
          if (e.shiftKey || !this.__sendOnEnter) return;
          if (this.handleListEnter()) {
            push(JSON.stringify(this.serialize()));
            return;
          }
          e.preventDefault();
          push('__send__');
        }, true);
      }
      // Chặn dán HTML bẩn từ web ngoài → chỉ dán văn bản thuần.
      if (!root.__zlxPasteBound) {
        root.__zlxPasteBound = true;
        root.addEventListener('paste', (e) => {
          const text = (e.clipboardData || window.clipboardData)?.getData('text/plain');
          if (typeof text === 'string' && text.length > 0) {
            e.preventDefault();
            api.insertText(text);
          }
        });
      }
      // Đặt con trỏ ở cuối nội dung hiện có.
      root.focus();
      const sel = window.getSelection();
      const r = document.createRange();
      const last = root.lastChild || root;
      r.selectNodeContents(last);
      r.collapse(false);
      sel.removeAllRanges();
      sel.addRange(r);
    },

    clear() {
      const root = el();
      if (!root) return;
      root.innerHTML = '<div><br></div>';
      this.typingFmt = EMPTY_FMT();
      updateEmptyAttr(root);
    },

    insertText(str) {
      const root = el();
      if (!root) return;
      root.focus();
      ensureLines(root);
      let r = getSelectionRange(root);
      if (!r) {
        r = document.createRange();
        r.selectNodeContents(root.lastChild || root);
        r.collapse(false);
      }
      r.deleteContents();
      const parts = String(str).replace(/\r\n/g, '\n').split('\n');
      let lastNode = null;
      parts.forEach((p, idx) => {
        if (idx > 0) {
          const br = document.createElement('br');
          r.insertNode(br);
          r.setStartAfter(br);
        }
        const tn = document.createTextNode(p);
        r.insertNode(tn);
        r.setStartAfter(tn);
        lastNode = tn;
      });
      if (lastNode) {
        r.setStartAfter(lastNode);
        r.collapse(true);
        const sel = window.getSelection();
        sel.removeAllRanges();
        sel.addRange(r);
      }
      updateEmptyAttr(root);
    },

    apply(kind, val) {
      const root = el();
      if (!root) return this.serialize();
      root.focus();
      ensureLines(root);
      const sel = window.getSelection();
      let range = getSelectionRange(root);
      if (!range) {
        range = document.createRange();
        range.selectNodeContents(root.lastChild || root);
        range.collapse(false);
        sel.removeAllRanges();
        sel.addRange(range);
      }

      if (kind === 'clear') {
        if (range.collapsed) {
          const plain = this.serialize().text;
          this.init(plain);
        } else {
          this._applyToSelection(root, range, () => EMPTY_FMT());
        }
        this.typingFmt = EMPTY_FMT();
        updateEmptyAttr(root);
        return this.serialize();
      }

      if (kind === 'list') {
        const listKind = val; // 'lst_1' | 'lst_2'
        const startLine = lineOf(range.startContainer, root) || root.firstChild;
        const endLine = lineOf(range.endContainer, root) || startLine;
        const lines = [];
        let inRange = false;
        for (const ch of Array.from(root.children)) {
          if (ch === startLine) inRange = true;
          if (inRange) lines.push(ch);
          if (ch === endLine) break;
        }
        if (lines.length === 0 && startLine) lines.push(startLine);
        const allSame = lines.every(l => l.getAttribute('data-list') === listKind);
        for (const l of lines) {
          if (allSame) l.removeAttribute('data-list');
          else l.setAttribute('data-list', listKind);
        }
        updateEmptyAttr(root);
        return this.serialize();
      }

      if (range.collapsed) {
        // Đổi định dạng cho chữ sắp gõ tại vị trí con trỏ (không ảnh hưởng chữ cũ / dòng khác).
        const cur = readFmtFromNode(range.startContainer, root);
        const next = { ...cur };
        if (kind === 'bold') next.b = !next.b;
        else if (kind === 'italic') next.i = !next.i;
        else if (kind === 'underline') next.u = !next.u;
        else if (kind === 'strike') next.s = !next.s;
        else if (kind === 'color') next.c = (val || '');
        else if (kind === 'size') next.f = (next.f === Number(val) ? 0 : Number(val));
        this.typingFmt = next;

        const span = document.createElement('span');
        applySpanCss(span, next);
        const zw = document.createTextNode(ZWSP);
        span.appendChild(zw);
        // Nếu đang nằm trong span.rf thì tách ra bên cạnh để không lồng span sâu.
        const parentSpan = range.startContainer.nodeType === 3
          ? range.startContainer.parentElement?.closest('span.rf')
          : range.startContainer.closest?.('span.rf');
        if (parentSpan && root.contains(parentSpan) && range.startContainer.nodeType === 3) {
          const tn = range.startContainer;
          const off = range.startOffset;
          if (off === tn.nodeValue.length) {
            parentSpan.after(span);
          } else if (off === 0) {
            parentSpan.before(span);
          } else {
            const after = tn.splitText(off);
            const rightSpan = parentSpan.cloneNode(false);
            rightSpan.appendChild(after);
            parentSpan.after(span, rightSpan);
          }
        } else {
          range.insertNode(span);
        }
        const nr = document.createRange();
        nr.setStart(zw, 1);
        nr.collapse(true);
        sel.removeAllRanges();
        sel.addRange(nr);
        updateEmptyAttr(root);
        return this.serialize();
      }

      // Đang bôi đen một đoạn chữ: chỉ đổi đúng phần đang bôi đen!
      const nodes = collectTextNodesInRange(root, range);
      const allActive = nodes.length > 0 && nodes.every(n => {
        const f = readFmtFromNode(n, root);
        if (kind === 'bold') return f.b;
        if (kind === 'italic') return f.i;
        if (kind === 'underline') return f.u;
        if (kind === 'strike') return f.s;
        if (kind === 'size') return f.f === Number(val);
        return false;
      });
      this._applyToSelection(root, range, (f) => {
        const nf = { ...f };
        if (kind === 'bold') nf.b = !allActive;
        else if (kind === 'italic') nf.i = !allActive;
        else if (kind === 'underline') nf.u = !allActive;
        else if (kind === 'strike') nf.s = !allActive;
        else if (kind === 'color') nf.c = (val || '');
        else if (kind === 'size') nf.f = allActive ? 0 : Number(val);
        return nf;
      });
      updateEmptyAttr(root);
      return this.serialize();
    },

    _applyToSelection(root, range, mutator) {
      const sel = window.getSelection();
      const startC = range.startContainer, startO = range.startOffset;
      const endC = range.endContainer, endO = range.endOffset;
      const rawNodes = collectTextNodesInRange(root, range);
      const created = [];

      for (const tn of rawNodes) {
        let target = tn;
        let s = (tn === startC) ? startO : 0;
        let e = (tn === endC) ? endO : tn.nodeValue.length;
        if (e <= s) continue;
        if (e < target.nodeValue.length) target.splitText(e);
        if (s > 0) target = target.splitText(s);

        const curFmt = readFmtFromNode(target, root);
        const newFmt = mutator(curFmt);
        const text = target.nodeValue;
        const pSpan = target.parentElement && target.parentElement.matches('span.rf') ? target.parentElement : null;

        let replacement;
        if (fmtHasAny(newFmt)) {
          replacement = document.createElement('span');
          applySpanCss(replacement, newFmt);
          replacement.appendChild(document.createTextNode(text));
        } else {
          replacement = document.createTextNode(text);
        }

        if (pSpan && root.contains(pSpan)) {
          // Tách các node anh em bên trái/phải của pSpan để không làm đổi màu phần chữ ngoài vùng chọn.
          const leftNodes = [];
          const rightNodes = [];
          let seen = false;
          for (const ch of Array.from(pSpan.childNodes)) {
            if (ch === target) { seen = true; continue; }
            if (!seen) leftNodes.push(ch);
            else rightNodes.push(ch);
          }
          const frag = document.createDocumentFragment();
          if (leftNodes.length) {
            const ls = pSpan.cloneNode(false);
            leftNodes.forEach(n => ls.appendChild(n));
            frag.appendChild(ls);
          }
          frag.appendChild(replacement);
          if (rightNodes.length) {
            const rs = pSpan.cloneNode(false);
            rightNodes.forEach(n => rs.appendChild(n));
            frag.appendChild(rs);
          }
          pSpan.replaceWith(frag);
        } else {
          target.replaceWith(replacement);
        }
        created.push(replacement);
      }

      if (created.length > 0) {
        const nr = document.createRange();
        nr.setStartBefore(created[0]);
        nr.setEndAfter(created[created.length - 1]);
        sel.removeAllRanges();
        sel.addRange(nr);
      }
    },

    handleListEnter() {
      const root = el();
      if (!root) return false;
      const r = getSelectionRange(root);
      if (!r || !r.collapsed) return false;
      const ln = lineOf(r.startContainer, root);
      if (ln && ln.hasAttribute('data-list')) {
        const clean = (ln.innerText || '').replace(/\u200B/g, '').trim();
        if (clean === '') {
          ln.removeAttribute('data-list');
          return true;
        }
      }
      return false;
    },

    serialize() {
      const root = el();
      if (!root) return { text: '', styles: [], active: EMPTY_FMT() };
      updateEmptyAttr(root);

      let outText = '';
      const styles = [];
      const lineNodes = [];
      // Gom các dòng trực tiếp (hỗ trợ cả DIV/P lẫn text trần khi người dùng xoá hết).
      let curInline = [];
      const flushInline = () => {
        if (curInline.length) {
          lineNodes.push({ list: '', nodes: curInline });
          curInline = [];
        }
      };
      for (const ch of Array.from(root.childNodes)) {
        if (ch.nodeType === 1 && (ch.tagName === 'DIV' || ch.tagName === 'P')) {
          flushInline();
          lineNodes.push({ list: ch.getAttribute('data-list') || '', nodes: [ch] });
        } else {
          curInline.push(ch);
        }
      }
      flushInline();

      lineNodes.forEach((ln, li) => {
        if (li > 0) outText += '\n';
        const lineStart = outText.length;
        const runs = [];

        const walk = (node, inheritedFmt) => {
          if (node.nodeType === 3) {
            const clean = (node.nodeValue || '').replace(/\u200B/g, '');
            if (!clean) return;
            const st = fmtTokens(inheritedFmt);
            const start = outText.length;
            outText += clean;
            if (st) {
              const prev = runs[runs.length - 1];
              if (prev && prev.st === st && prev.start + prev.len === start) {
                prev.len += clean.length;
              } else {
                runs.push({ start, len: clean.length, st });
              }
            }
          } else if (node.nodeType === 1) {
            if (node.tagName === 'BR') return;
            const f = { ...inheritedFmt };
            const tag = node.tagName;
            if (node.dataset?.b === '1' || tag === 'B' || tag === 'STRONG') f.b = true;
            if (node.dataset?.i === '1' || tag === 'I' || tag === 'EM') f.i = true;
            if (node.dataset?.u === '1' || tag === 'U') f.u = true;
            if (node.dataset?.s === '1' || tag === 'S' || tag === 'STRIKE' || tag === 'DEL') f.s = true;
            if (node.dataset?.c) f.c = node.dataset.c;
            if (node.dataset?.f) f.f = parseInt(node.dataset.f, 10) || 0;
            for (const c of Array.from(node.childNodes)) walk(c, f);
          }
        };

        for (const n of ln.nodes) walk(n, EMPTY_FMT());
        const lineLen = outText.length - lineStart;
        if (ln.list && lineLen > 0) {
          styles.push({ start: lineStart, len: lineLen, st: ln.list });
        }
        for (const run of runs) styles.push(run);
      });

      // Xác định format đang hoạt động tại vị trí con trỏ để sáng đúng nút trên thanh Aa.
      const r = getSelectionRange(root);
      const active = r ? readFmtFromNode(r.startContainer, root) : this.typingFmt;
      return { text: outText, styles, active };
    }
  };

  window.__zlxRich = api;
})();
"#;

/// Đồng bộ kết quả từ `window.__zlxRich.serialize()` vào các Signal Dioxus (`draft`, `rich_styles_json`, `composer_fmt`).
fn apply_rich_sync_payload(mut ui: Ui, raw_json: &str) {
    let Ok(parsed) = serde_json::from_str::<Value>(raw_json) else {
        return;
    };
    if let Some(t) = parsed.get("text").and_then(Value::as_str) {
        if *ui.draft.read() != t {
            ui.draft.set(t.to_string());
        }
    }
    if let Some(arr) = parsed.get("styles").and_then(Value::as_array) {
        let next = if arr.is_empty() {
            None
        } else {
            Some(Value::Array(arr.clone()))
        };
        if *ui.rich_styles_json.read() != next {
            ui.rich_styles_json.set(next);
        }
    }
    if let Some(act) = parsed.get("active").and_then(Value::as_object) {
        let f = ComposerFmt {
            bold: act.get("b").and_then(Value::as_bool).unwrap_or(false),
            italic: act.get("i").and_then(Value::as_bool).unwrap_or(false),
            underline: act.get("u").and_then(Value::as_bool).unwrap_or(false),
            strike: act.get("s").and_then(Value::as_bool).unwrap_or(false),
            font_size: act
                .get("f")
                .and_then(Value::as_u64)
                .filter(|&v| v > 0)
                .map(|v| v as u8),
            color: act
                .get("c")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
        };
        if *ui.composer_fmt.read() != f {
            ui.composer_fmt.set(f);
        }
    }
}

fn sync_rich_from_dom(ui: Ui) {
    spawn(async move {
        if let Ok(val) = document::eval(
            "window.__zlxRich ? JSON.stringify(window.__zlxRich.serialize()) : ''",
        )
        .await
        {
            if let Some(s) = val.as_str().filter(|s| !s.is_empty()) {
                apply_rich_sync_payload(ui, s);
            }
        }
    });
}

fn rich_exec(ui: Ui, kind: &'static str, val: String) {
    let k_js = serde_json::to_string(kind).unwrap_or_else(|_| "\"\"".into());
    let v_js = serde_json::to_string(&val).unwrap_or_else(|_| "\"\"".into());
    spawn(async move {
        let js = format!(
            "window.__zlxRich ? JSON.stringify(window.__zlxRich.apply({k_js}, {v_js})) : ''"
        );
        if let Ok(res) = document::eval(&js).await {
            if let Some(s) = res.as_str().filter(|s| !s.is_empty()) {
                apply_rich_sync_payload(ui, s);
            }
        }
    });
}

fn rich_insert_symbol(ui: Ui, text: String) {
    let t_js = serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".into());
    spawn(async move {
        let js = format!(
            "window.__zlxRich ? (window.__zlxRich.insertText({t_js}), JSON.stringify(window.__zlxRich.serialize())) : ''"
        );
        if let Ok(res) = document::eval(&js).await {
            if let Some(s) = res.as_str().filter(|s| !s.is_empty()) {
                apply_rich_sync_payload(ui, s);
            }
        }
    });
}

/// Biên dịch nội dung đang soạn + trạng thái `ComposerFmt` thành `(plain_text, Some(styles[]))`
/// chuẩn Zalo PC (`textProperties.styles`, hệ toạ độ UTF-16 `start`/`len` + token `b,i,u,s,f_*,c_*,lst_1,lst_2`).
///
/// Hỗ trợ đồng thời:
/// - Style toàn tin từ thanh `Aa` (`bold`, `italic`, `underline`, `strike`, `font_size`, `color`)
/// - Cú pháp inline (`**đậm**`, `*nghiêng*`, `__gạch chân__`, `~~gạch ngang~~`)
/// - Danh sách từng dòng (`• ` / `- ` → `lst_1`, `1. ` / `2. ` → `lst_2`).
pub fn compile_rich_draft(raw: &str, fmt: &ComposerFmt) -> (String, Option<Value>) {
    let mut out_text = String::with_capacity(raw.len());
    let mut styles: Vec<Value> = Vec::new();
    let mut u16_cursor: usize = 0;

    let base_toks = fmt.base_tokens();
    let lines: Vec<&str> = raw.split('\n').collect();

    for (li, raw_line) in lines.iter().enumerate() {
        if li > 0 {
            out_text.push('\n');
            u16_cursor += 1;
        }
        let line_u16_start = u16_cursor;

        // Nhận diện danh sách dấu chấm (`• `, `- `) hoặc đánh số (`1. `, `2) `).
        let (list_tok, content_slice) = detect_list_prefix(raw_line);

        // Phân tích các cụm inline `**...**`, `__...__`, `~~...~~`, `*...*` trên dòng.
        let mut inline_runs: Vec<(usize, usize, &'static str)> = Vec::new();
        let clean_line = parse_inline_markers(content_slice, u16_cursor, &mut inline_runs);
        let line_u16_len: usize = clean_line.encode_utf16().count();

        out_text.push_str(&clean_line);
        u16_cursor += line_u16_len;

        if line_u16_len > 0 {
            let mut line_toks = base_toks.clone();
            if let Some(lt) = list_tok {
                line_toks.push(lt.to_string());
            }
            if !line_toks.is_empty() {
                styles.push(json!({
                    "start": line_u16_start,
                    "len": line_u16_len,
                    "st": line_toks.join(","),
                }));
            }
            for (st, len, tok) in inline_runs {
                if len > 0 {
                    styles.push(json!({
                        "start": st,
                        "len": len,
                        "st": tok,
                    }));
                }
            }
        }
    }

    if styles.is_empty() {
        (raw.to_string(), None)
    } else {
        (out_text, Some(Value::Array(styles)))
    }
}

fn detect_list_prefix(line: &str) -> (Option<&'static str>, &str) {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed
        .strip_prefix("• ")
        .or_else(|| trimmed.strip_prefix("- "))
    {
        if !rest.is_empty() {
            return (Some("lst_1"), rest);
        }
    }
    // Đánh số: `1. nội dung`, `12. nội dung`
    let bytes = trimmed.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() && digits < 3 {
        digits += 1;
    }
    if digits > 0 && digits + 1 < bytes.len() && bytes[digits] == b'.' && bytes[digits + 1] == b' ' {
        let rest = &trimmed[digits + 2..];
        if !rest.is_empty() {
            return (Some("lst_2"), rest);
        }
    }
    (None, line)
}

fn parse_inline_markers(
    input: &str,
    base_u16: usize,
    out_runs: &mut Vec<(usize, usize, &'static str)>,
) -> String {
    let mut clean = String::with_capacity(input.len());
    let mut u16_pos = base_u16;
    let mut i = 0usize;
    let markers: &[(&str, &'static str)] = &[
        ("**", "b"),
        ("__", "u"),
        ("~~", "s"),
        ("*", "i"),
    ];

    while i < input.len() {
        let rest = &input[i..];
        let mut matched = false;
        for &(delim, tok) in markers {
            if let Some(after_open) = rest.strip_prefix(delim) {
                if let Some(close_rel) = after_open.find(delim) {
                    let inner = &after_open[..close_rel];
                    if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                        let inner_u16 = inner.encode_utf16().count();
                        out_runs.push((u16_pos, inner_u16, tok));
                        clean.push_str(inner);
                        u16_pos += inner_u16;
                        i += delim.len() + close_rel + delim.len();
                        matched = true;
                        break;
                    }
                }
            }
        }
        if !matched {
            if let Some(ch) = rest.chars().next() {
                clean.push(ch);
                u16_pos += ch.len_utf16();
                i += ch.len_utf8();
            } else {
                break;
            }
        }
    }
    clean
}

/// Trích đoạn `@query` ở cuối `draft` nếu người dùng đang gõ mention trong nhóm.
/// Trả `(byte_index_of_at, query)`.
pub fn trailing_mention_query(draft: &str) -> Option<(usize, &str)> {
    let at = draft.rfind('@')?;
    if at > 0 {
        let prev = draft[..at].chars().last()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let q = &draft[at + 1..];
    if q.contains('\n') || q.chars().count() > 32 {
        return None;
    }
    Some((at, q))
}

/// Nhận diện từ khoá gợi ý sticker tự động từ kho sticker khi người dùng đang gõ câu ngắn.
pub fn sticker_suggest_keyword(draft: &str) -> Option<&'static str> {
    let t = draft.trim().to_lowercase();
    if t.is_empty()
        || t.chars().count() > 26
        || t.contains('\n')
        || t.starts_with('/')
        || t.starts_with('@')
        || t.contains("http://")
        || t.contains("https://")
    {
        return None;
    }
    const RULES: &[(&[&str], &str)] = &[
        (&["xin chào", "chào", "hello", "hi ", "hii", "helo", "alo"], "xin chào"),
        (&["ok", "oke", "okie", "okay", "được", "nhất trí", "đồng ý"], "ok"),
        (&["haha", "hihi", "hehe", "kaka", "cười", "buồn cười", "lol"], "cười"),
        (&["cảm ơn", "cám ơn", "thanks", "thank", "tks", "ty"], "cảm ơn"),
        (&["xin lỗi", "sorry", "sr ", "sory"], "xin lỗi"),
        (&["ngủ ngon", "đi ngủ", "ngủ thôi", "buồn ngủ", "good night"], "ngủ"),
        (&["yêu", "thương", "love", "tim", "nhớ"], "yêu"),
        (&["buồn", "khóc", "huhu", "chán", "mệt"], "buồn"),
        (&["tuyệt", "đỉnh", "xịn", "ngon", "quá đỉnh", "xuất sắc"], "tuyệt vời"),
        (&["chờ", "đợi", "bận", "xíu", "chút"], "chờ"),
        (&["ăn", "đói", "trà sữa", "cà phê", "nhậu"], "ăn"),
        (&["bye", "tạm biệt", "pp", "bái bai"], "tạm biệt"),
        (&["chúc mừng", "sinh nhật", "hpbd"], "chúc mừng"),
    ];
    for (triggers, kw) in RULES {
        for pat in *triggers {
            let p = pat.trim();
            if t == p || t.starts_with(&format!("{p} ")) || t.ends_with(&format!(" {p}")) || (p.len() >= 4 && t.contains(p)) {
                return Some(kw);
            }
        }
    }
    None
}

/// Đo nội dung thật và đặt height trực tiếp (không phụ thuộc field-sizing).
fn grow_draft() {
    let js = format!(
        "(()=>{{const t=document.getElementById('draft');if(!t)return;t.style.height='{DRAFT_MIN}px';const h=Math.min(Math.max(t.scrollHeight,{DRAFT_MIN}),{DRAFT_MAX});t.style.height=h+'px';t.style.overflowY=t.scrollHeight>{DRAFT_MAX}?'auto':'hidden';}})()"
    );
    let _ = document::eval(&js);
}

/// Bộ điều khiển native cho `<textarea id="draft">` (uncontrolled để tương thích 100% với bộ gõ
/// tiếng Việt `fcitx5`/`ngosen`/`unikey`/`bamboo` & `ibus` — không bao giờ bị Dioxus ghi đè `.value`
/// khi đang gõ nhanh hoặc đang composition, đồng thời auto-grow đồng bộ không tốn IPC eval mỗi phím).
const DRAFT_IME_JS: &str = r#"
(() => {
  if (window.__zlxDraft) return;
  const MIN_H = 32, MAX_H = 158;
  function autoGrow(t) {
    if (!t) return;
    t.style.height = MIN_H + 'px';
    const h = Math.min(Math.max(t.scrollHeight, MIN_H), MAX_H);
    t.style.height = h + 'px';
    t.style.overflowY = t.scrollHeight > MAX_H ? 'auto' : 'hidden';
  }
  window.__zlxDraft = {
    attach(initVal) {
      const t = document.getElementById('draft');
      if (!t) return;
      if (typeof initVal === 'string' && t.value !== initVal) {
        t.__zlxAllowSet = true;
        t.value = initVal;
        t.__zlxAllowSet = false;
      }
      autoGrow(t);
      if (t.__zlxDraftBound) return;
      t.__zlxDraftBound = true;
      t.addEventListener('compositionstart', () => { t.__zlxComposing = true; });
      t.addEventListener('compositionend', () => {
        t.__zlxComposing = false;
        t.__zlxLastInputAt = performance.now();
        autoGrow(t);
      });
      t.addEventListener('input', () => {
        t.__zlxLastInputAt = performance.now();
        autoGrow(t);
      });
    },
    setValue(val, focusEnd) {
      const t = document.getElementById('draft');
      if (!t) return;
      const next = String(val ?? '');
      t.__zlxAllowSet = true;
      t.value = next;
      t.__zlxAllowSet = false;
      autoGrow(t);
      if (focusEnd) {
        t.focus();
        try { t.setSelectionRange(next.length, next.length); } catch (_) {}
      }
    },
    readAndClear() {
      const t = document.getElementById('draft');
      if (!t) return null;
      const v = t.value;
      t.__zlxAllowSet = true;
      t.value = '';
      t.__zlxAllowSet = false;
      autoGrow(t);
      return v;
    },
    isComposing() {
      const t = document.getElementById('draft');
      return !!(t && t.__zlxComposing);
    }
  };
})();
"#;

/// Cập nhật nội dung ô soạn tin một cách chủ động từ Rust (xoá sau khi gửi, chèn `@mention`,
/// chèn emoji từ picker, đổi hội thoại) mà KHÔNG dùng controlled `value: "{draft}"`.
pub(crate) fn set_draft_programmatic(mut ui: Ui, val: String, focus_end: bool) {
    let val_js = serde_json::to_string(&val).unwrap_or_else(|_| "\"\"".into());
    ui.draft.set(val);
    let f = if focus_end { "true" } else { "false" };
    let js = format!(
        "(()=>{{if(window.__zlxDraft){{window.__zlxDraft.setValue({val_js},{f});}}else{{const t=document.getElementById('draft');if(t){{t.__zlxAllowSet=true;t.value={val_js};t.__zlxAllowSet=false;if({f})t.focus();}}}}}})()"
    );
    let _ = document::eval(&js);
}

#[component]
pub fn Composer(ui: Ui) -> Element {
    let lang = ui.lang();
    let draft = ui.draft.read().clone();
    let pending_att = ui.pending_attachments.read().clone();
    let can_send = !draft.trim().is_empty() || !pending_att.is_empty();
    let picker_open = *ui.sticker_open.read();
    let tab = *ui.pick_tab.read();
    let fmt_open = *ui.composer_fmt_open.read();
    let fmt = ui.composer_fmt.read().clone();
    let mut show_symbols = use_signal(|| false);
    let sym_open = *show_symbols.read();
    let send_on_enter = ui.shell_settings.read().send_on_enter;
    let typing = *ui.typing_until.read() > crate::ui::common::now_ms() as u64;
    let active_title = ui
        .active
        .read()
        .as_ref()
        .and_then(|tid| ui.threads.read().iter().find(|t| &t.id == tid).map(|t| t.name.clone()))
        .unwrap_or_default();
    let is_group = ui
        .active
        .read()
        .as_ref()
        .and_then(|tid| ui.threads.read().iter().find(|t| &t.id == tid).map(|t| t.group))
        .unwrap_or(false);
    let mention_ctx = if is_group {
        trailing_mention_query(&draft).map(|(at, q)| {
            let ql = q.to_lowercase();
            let members: Vec<crate::api::GroupMember> = ui
                .group_info
                .read()
                .members
                .iter()
                .filter(|m| !m.name.is_empty())
                .filter(|m| ql.is_empty() || m.name.to_lowercase().contains(&ql))
                .take(6)
                .cloned()
                .collect();
            (at, members)
        })
    } else {
        None
    };

    let suggest_kw = if !picker_open {
        sticker_suggest_keyword(&draft)
    } else {
        None
    };
    let suggest_res = use_resource(use_reactive!(|suggest_kw| async move {
        let Some(kw) = suggest_kw else {
            return Vec::<crate::api::StickerHit>::new();
        };
        tokio::time::sleep(std::time::Duration::from_millis(180)).await;
        crate::api::suggest_stickers(kw).await
    }));
    let suggested_stickers: Vec<crate::api::StickerHit> = suggest_res
        .read()
        .as_ref()
        .cloned()
        .unwrap_or_default();

    // Chỉ reset chiều cao khi draft về rỗng (vừa gửi xong); lúc gõ đã đo ngay
    // trong `oninput` để tránh double WebKit IPC eval mỗi phím bấm.
    use_effect(move || {
        let empty = ui.draft.read().is_empty();
        if empty {
            grow_draft();
        }
    });

    let mut comp_drag_depth = use_signal(|| 0i32);
    let comp_dragging = *comp_drag_depth.read() > 0;

    rsx! {
        div {
            class: if comp_dragging { "composer-wrap drag-active" } else { "composer-wrap" },
            ondragenter: move |e| {
                if crate::ui::common::is_os_file_drag(&e) {
                    e.prevent_default();
                    e.stop_propagation();
                    let next = comp_drag_depth.peek().saturating_add(1);
                    comp_drag_depth.set(next);
                }
            },
            ondragover: move |e| {
                if crate::ui::common::is_os_file_drag(&e) {
                    e.prevent_default();
                    e.stop_propagation();
                    if *comp_drag_depth.peek() <= 0 {
                        comp_drag_depth.set(1);
                    }
                }
            },
            ondragleave: move |e| {
                e.stop_propagation();
                let next = (*comp_drag_depth.peek() - 1).max(0);
                comp_drag_depth.set(next);
            },
            ondrop: move |e| {
                comp_drag_depth.set(0);
                if crate::ui::common::is_os_file_drag(&e) {
                    e.prevent_default();
                    e.stop_propagation();
                    let paths = crate::ui::common::extract_dropped_file_paths(&e);
                    if !paths.is_empty() {
                        crate::queue_pending_files(ui, paths);
                    }
                }
            },
            if comp_dragging {
                div { class: "composer-drop-hint",
                    Icon { name: "paperclip".to_string(), size: 14 }
                    span { "{t(lang, \"Thả tệp để đính kèm — có thể gõ thêm tin nhắn rồi gửi\", \"Drop files to attach — add text then send\")}" }
                }
            }
            // Probe nhận sự kiện native từ `#rich-draft` (RICH_EDITOR_JS):
            // payload JSON serialize → sync draft/styles; `__send__` → gửi tin.
            if fmt_open {
                input {
                    id: "rich-probe",
                    class: "vp-probe",
                    value: "",
                    tabindex: "-1",
                    aria_hidden: "true",
                    oninput: move |e| {
                        let v = e.value();
                        if v == "__send__" {
                            crate::send_text_now(ui);
                        } else if v.starts_with('{') {
                            apply_rich_sync_payload(ui, &v);
                        }
                    },
                }
            }
            if typing && !active_title.is_empty() {
                div { class: "typing-pill",
                    span { class: "typing-dots",
                        span {}
                        span {}
                        span {}
                    }
                    span { class: "typing-who",
                        if lang.is_en() {
                            "{active_title} is typing"
                        } else {
                            "{active_title} đang soạn tin"
                        }
                    }
                }
            }
            if picker_open {
                div {
                    class: "picker-scrim",
                    onclick: move |_| {
                        let mut ui = ui;
                        ui.sticker_open.set(false);
                    },
                }
                Picker { ui }
            }
            if let Some((at_pos, members)) = mention_ctx.filter(|(_, m)| !m.is_empty()) {
                div { class: "mention-pop",
                    div { class: "mention-head", "{t(lang, \"Nhắc thành viên\", \"Mention member\")}" }
                    for m in members {
                        {
                            let mname = m.name.clone();
                            let base = draft[..at_pos].to_string();
                            rsx! {
                                button {
                                    key: "mn-{m.uid}",
                                    class: "mention-row",
                                    onclick: move |_| {
                                        set_draft_programmatic(ui, format!("{base}@{mname} "), true);
                                    },
                                    Avatar {
                                        src: m.avatar.clone(),
                                        name: m.name.clone(),
                                        size: 26,
                                        group: false,
                                        oa: false,
                                    }
                                    span { class: "mention-name", "{m.name}" }
                                    if m.admin {
                                        span { class: "mention-role", "{t(lang, \"Trưởng nhóm\", \"Group owner\")}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !suggested_stickers.is_empty() && suggest_kw.is_some() {
                div { class: "sticker-suggest-bar",
                    span { class: "sticker-suggest-lbl", "{t(lang, \"Gợi ý\", \"Suggestions\")}" }
                    for st in suggested_stickers.iter().take(7) {
                        {
                            let sid = st.id;
                            let cid = st.cat_id;
                            let kind = st.kind;
                            let url = if st.url.trim().is_empty() {
                                crate::api::sticker_url(sid, 130)
                            } else {
                                st.url.clone()
                            };
                            rsx! {
                                button {
                                    key: "ss-{sid}-{cid}",
                                    class: "sticker-suggest-btn",
                                    r#type: "button",
                                    title: t(lang, "Gửi sticker gợi ý", "Send suggested sticker"),
                                    onclick: move |_| {
                                        set_draft_programmatic(ui, String::new(), false);
                                        crate::send_sticker_now(ui, sid, cid, kind);
                                    },
                                    crate::ui::common::Img {
                                        src: url,
                                        class: "sticker-suggest-img".to_string(),
                                        width: 96,
                                        fallback: String::new(),
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(r) = ui.reply_to.read().clone() {
                div { class: "reply-bar",
                    div { class: "reply-stripe" }
                    div { class: "reply-meta",
                        div { class: "reply-name", if r.mine { "{t(lang, \"Bạn\", \"You\")}" } else { "{r.sender}" } }
                        div { class: "reply-text",
                            if r.text.trim().is_empty() { "{t(lang, \"[Nội dung]\", \"[Content]\")}" } else { "{r.text}" }
                        }
                    }
                    button {
                        class: "icon-btn",
                        title: t(lang, "Bỏ trả lời", "Cancel reply"),
                        onclick: move |_| {
                            let mut ui = ui;
                            ui.reply_to.set(None);
                            let _ = document::eval("document.getElementById('draft')?.focus();");
                        },
                        Icon { name: "close".to_string(), size: 14 }
                    }
                }
            }
            if !pending_att.is_empty() {
                div { class: "attach-preview-bar",
                    div { class: "attach-preview-head",
                        span { class: "attach-preview-count",
                            if lang.is_en() {
                                if pending_att.len() == 1 {
                                    "1 attachment"
                                } else {
                                    "{pending_att.len()} attachments"
                                }
                            } else {
                                "{pending_att.len()} ảnh/tệp đính kèm"
                            }
                        }
                        button {
                            class: "attach-preview-clear",
                            r#type: "button",
                            onclick: move |_| {
                                let mut ui = ui;
                                ui.pending_attachments.set(Vec::new());
                            },
                            "{t(lang, \"Xoá tất cả\", \"Clear all\")}"
                        }
                    }
                    div { class: "attach-preview-list",
                        for (idx, item) in pending_att.iter().enumerate() {
                            div { key: "pa-{idx}-{item.path}", class: "attach-tile",
                                if item.is_image && !item.preview_url.is_empty() {
                                    img {
                                        class: "attach-tile-img",
                                        src: "{item.preview_url}",
                                        alt: "{item.name}",
                                    }
                                } else {
                                    div { class: "attach-tile-file",
                                        Icon { name: "file".to_string(), size: 18 }
                                        span { class: "attach-tile-name", "{item.name}" }
                                    }
                                }
                                button {
                                    class: "attach-tile-rm",
                                    r#type: "button",
                                    title: t(lang, "Bỏ ảnh/tệp này", "Remove this attachment"),
                                    onclick: move |_| {
                                        let mut ui = ui;
                                        let mut cur = ui.pending_attachments.read().clone();
                                        if idx < cur.len() {
                                            cur.remove(idx);
                                            ui.pending_attachments.set(cur);
                                        }
                                    },
                                    "×"
                                }
                            }
                        }
                        if pending_att.len() < 10 {
                            button {
                                class: "attach-tile-add",
                                r#type: "button",
                                title: t(lang, "Thêm ảnh khác (hoặc Ctrl+V để dán thêm)", "Add more photos (or Ctrl+V to paste)"),
                                onclick: move |_| crate::pick_image(ui),
                                Icon { name: "plus".to_string(), size: 18 }
                            }
                        }
                    }
                }
            }
            div { class: "composer-shell",
                div { class: "composer-tools",
                    button {
                        class: if picker_open { "tool on" } else { "tool" },
                        title: t(lang, "Biểu cảm Emoji · Sticker · GIF", "Emoji · Sticker · GIF"),
                        onclick: move |_| crate::open_picker(ui, tab),
                        Icon { name: "smile".to_string(), size: 17 }
                    }
                    button {
                        class: "tool",
                        title: t(lang, "Gửi ảnh (chọn nhiều)", "Send photos (multi-select)"),
                        onclick: move |_| crate::pick_image(ui),
                        Icon { name: "image".to_string(), size: 17 }
                    }
                    button {
                        class: "tool",
                        title: t(lang, "Gửi tệp (chọn nhiều)", "Send files (multi-select)"),
                        onclick: move |_| crate::pick_file(ui),
                        Icon { name: "clip".to_string(), size: 17 }
                    }
                    button {
                        class: if fmt_open { "tool fmt-aa on" } else { "tool fmt-aa" },
                        r#type: "button",
                        title: if fmt_open {
                            t(lang, "Thoát chế độ định dạng văn bản giàu (trở về soạn thường)", "Exit rich text formatting (return to plain text)")
                        } else {
                            t(lang, "Định dạng tin nhắn (Đậm, Nghiêng, Màu, Đánh số, Ký hiệu)", "Format message (Bold, Italic, Color, Lists, Symbols)")
                        },
                        onclick: move |_| {
                            let mut ui = ui;
                            let next = !*ui.composer_fmt_open.read();
                            if !next {
                                // Thoát chế độ Aa: reset hoàn toàn định dạng & styles để trả về ô soạn bình thường.
                                show_symbols.set(false);
                                ui.composer_fmt.set(ComposerFmt::default());
                                ui.rich_styles_json.set(None);
                                ui.composer_fmt_open.set(false);
                                spawn(async move {
                                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                                    let _ = document::eval("document.getElementById('draft')?.focus();");
                                    grow_draft();
                                });
                            } else {
                                ui.composer_fmt.set(ComposerFmt::default());
                                ui.rich_styles_json.set(None);
                                ui.composer_fmt_open.set(true);
                            }
                        },
                        span { class: "fmt-aa-lbl", "Aa" }
                    }
                    span {
                        class: "composer-kbd",
                        if send_on_enter {
                            "{t(lang, \"Enter gửi · Shift+Enter xuống dòng\", \"Enter to send · Shift+Enter for new line\")}"
                        } else {
                            "{t(lang, \"Ctrl+Enter gửi · Enter xuống dòng\", \"Ctrl+Enter to send · Enter for new line\")}"
                        }
                    }
                }
                if fmt_open {
                    div { class: "fmt-bar",
                        button {
                            class: if fmt.bold { "fmt-btn on" } else { "fmt-btn" },
                            r#type: "button",
                            title: t(lang, "In đậm vùng chọn hoặc chữ sắp gõ (Ctrl+B)", "Bold selection or next text (Ctrl+B)"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "bold", String::new()),
                            b { "B" }
                        }
                        button {
                            class: if fmt.italic { "fmt-btn on" } else { "fmt-btn" },
                            r#type: "button",
                            title: t(lang, "In nghiêng vùng chọn hoặc chữ sắp gõ (Ctrl+I)", "Italic selection or next text (Ctrl+I)"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "italic", String::new()),
                            i { "I" }
                        }
                        button {
                            class: if fmt.underline { "fmt-btn on" } else { "fmt-btn" },
                            r#type: "button",
                            title: t(lang, "Gạch chân vùng chọn hoặc chữ sắp gõ (Ctrl+U)", "Underline selection or next text (Ctrl+U)"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "underline", String::new()),
                            u { "U" }
                        }
                        button {
                            class: if fmt.strike { "fmt-btn on" } else { "fmt-btn" },
                            r#type: "button",
                            title: t(lang, "Gạch ngang vùng chọn hoặc chữ sắp gõ", "Strikethrough selection or next text"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "strike", String::new()),
                            s { "S" }
                        }
                        span { class: "fmt-sep" }
                        button {
                            class: if fmt.font_size == Some(13) { "fmt-btn on" } else { "fmt-btn" },
                            r#type: "button",
                            title: t(lang, "Chữ nhỏ (chuẩn Zalo f_13)", "Small text (Zalo f_13)"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "size", "13".to_string()),
                            "A-"
                        }
                        button {
                            class: if fmt.font_size == Some(18) { "fmt-btn on" } else { "fmt-btn" },
                            r#type: "button",
                            title: t(lang, "Chữ lớn (chuẩn Zalo f_18)", "Large text (Zalo f_18)"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "size", "18".to_string()),
                            "A+"
                        }
                        span { class: "fmt-sep" }
                        div { class: "fmt-colors",
                            for (hex, label_vi, label_en, css) in FMT_COLORS {
                                {
                                    let is_on = match (hex.is_empty(), fmt.color.as_deref()) {
                                        (true, None) => true,
                                        (false, Some(c)) => c == *hex,
                                        _ => false,
                                    };
                                    let hex_val = (*hex).to_string();
                                    let color_name = t(lang, label_vi, label_en);
                                    let color_tip = if lang.is_en() {
                                        format!("Text color: {color_name} (applies to selection or next text)")
                                    } else {
                                        format!("Màu chữ: {color_name} (áp dụng cho vùng chọn hoặc chữ tiếp theo)")
                                    };
                                    rsx! {
                                        button {
                                            key: "fc-{hex}",
                                            class: if is_on { "fmt-dot on" } else { "fmt-dot" },
                                            r#type: "button",
                                            title: "{color_tip}",
                                            style: "background:{css};",
                                            onmousedown: move |e| e.prevent_default(),
                                            onclick: move |_| rich_exec(ui, "color", hex_val.clone()),
                                        }
                                    }
                                }
                            }
                        }
                        span { class: "fmt-sep" }
                        button {
                            class: "fmt-btn",
                            r#type: "button",
                            title: t(lang, "Danh sách dấu chấm cho dòng hiện tại (• )", "Bulleted list for current line (• )"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "list", "lst_1".to_string()),
                            "•≡"
                        }
                        button {
                            class: "fmt-btn",
                            r#type: "button",
                            title: t(lang, "Danh sách đánh số cho dòng hiện tại (1. 2. 3.)", "Numbered list for current line (1. 2. 3.)"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "list", "lst_2".to_string()),
                            "1."
                        }
                        button {
                            class: if sym_open { "fmt-btn on" } else { "fmt-btn" },
                            r#type: "button",
                            title: t(lang, "Chèn ký hiệu nhanh (★ ✔ ➤ ⚡ 📌 …)", "Insert quick symbol (★ ✔ ➤ ⚡ 📌 …)"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| show_symbols.set(!sym_open),
                            "★"
                        }
                        button {
                            class: "fmt-btn fmt-clear",
                            r#type: "button",
                            title: t(lang, "Xoá định dạng vùng chọn (hoặc toàn bộ nếu không bôi đen)", "Clear formatting for selection (or all if nothing selected)"),
                            onmousedown: move |e| e.prevent_default(),
                            onclick: move |_| rich_exec(ui, "clear", String::new()),
                            "Tx"
                        }
                    }
                    if sym_open {
                        div { class: "fmt-sym-row",
                            for sym in QUICK_SYMBOLS {
                                {
                                    let s = (*sym).to_string();
                                    let sym_tip = format!("{} {sym}", t(lang, "Chèn", "Insert"));
                                    rsx! {
                                        button {
                                            key: "sym-{sym}",
                                            class: "fmt-sym-btn",
                                            r#type: "button",
                                            title: "{sym_tip}",
                                            onmousedown: move |e| e.prevent_default(),
                                            onclick: move |_| rich_insert_symbol(ui, format!("{s} ")),
                                            "{sym}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "composer",
                    if fmt_open {
                        div {
                            class: "draft rich-draft",
                            id: "rich-draft",
                            contenteditable: "true",
                            "data-placeholder": t(lang, "Nhập tin nhắn định dạng…", "Type a formatted message…"),
                            onmounted: move |_| {
                                let init_text = ui.draft.read().clone();
                                let init_js = serde_json::to_string(&init_text)
                                    .unwrap_or_else(|_| "\"\"".into());
                                let soe_js = if ui.shell_settings.read().send_on_enter {
                                    "true"
                                } else {
                                    "false"
                                };
                                spawn(async move {
                                    let _ = document::eval(RICH_EDITOR_JS).await;
                                    let _ = document::eval(&format!(
                                        "window.__zlxRich && window.__zlxRich.init({init_js}, {soe_js});"
                                    ))
                                    .await;
                                    sync_rich_from_dom(ui);
                                });
                            },
                            oninput: move |_| {
                                crate::typing_ping(ui);
                                sync_rich_from_dom(ui);
                            },
                            onmouseup: move |_| sync_rich_from_dom(ui),
                            onkeyup: move |_| sync_rich_from_dom(ui),
                            onkeydown: move |e| {
                                let ctrl = e.modifiers().ctrl() || e.modifiers().meta();
                                // Enter xử lý hoàn toàn bằng native listener trong
                                // RICH_EDITOR_JS (probe `rich-probe`) — đỡ lệch
                                // event synthetic trên contenteditable.
                                if ctrl && matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("b")) {
                                    e.prevent_default();
                                    rich_exec(ui, "bold", String::new());
                                } else if ctrl && matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("i")) {
                                    e.prevent_default();
                                    rich_exec(ui, "italic", String::new());
                                } else if ctrl && matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("u")) {
                                    e.prevent_default();
                                    rich_exec(ui, "underline", String::new());
                                } else if ctrl
                                    && matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("v"))
                                {
                                    crate::paste_clipboard_media(ui, false);
                                }
                            },
                        }
                    } else {
                        textarea {
                            class: "draft",
                            id: "draft",
                            rows: "1",
                            placeholder: t(lang, "Nhập tin nhắn…", "Type a message…"),
                            onmounted: move |_| {
                                let init_val = ui.draft.peek().clone();
                                let init_js = serde_json::to_string(&init_val)
                                    .unwrap_or_else(|_| "\"\"".into());
                                spawn(async move {
                                    let _ = document::eval(DRAFT_IME_JS).await;
                                    let _ = document::eval(&format!(
                                        "window.__zlxDraft && window.__zlxDraft.attach({init_js});"
                                    ))
                                    .await;
                                });
                            },
                            oninput: move |e| {
                                let mut ui = ui;
                                let val = e.value();
                                if let Some(converted) =
                                    crate::emoji_shortcode::convert_instant_shortcode(&val)
                                {
                                    // Chỉ ghi lại DOM khi vừa gõ xong mã biểu cảm (có dấu cách kết thúc),
                                    // tuyệt đối không ghi ngược `.value` khi gõ tiếng Việt bình thường.
                                    set_draft_programmatic(ui, converted, true);
                                } else {
                                    ui.draft.set(val);
                                }
                                crate::typing_ping(ui);
                            },
                            onkeydown: move |e| {
                                let ctrl = e.modifiers().ctrl() || e.modifiers().meta();
                                if e.key() == Key::Enter && !e.is_composing() {
                                    let should_send = if send_on_enter {
                                        !e.modifiers().shift()
                                    } else {
                                        ctrl
                                    };
                                    if should_send {
                                        e.prevent_default();
                                        crate::send_text_now(ui);
                                    }
                                } else if ctrl && matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("b")) {
                                    e.prevent_default();
                                    let mut ui = ui;
                                    ui.composer_fmt_open.set(true);
                                } else if ctrl && matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("i")) {
                                    e.prevent_default();
                                    let mut ui = ui;
                                    ui.composer_fmt_open.set(true);
                                } else if ctrl && matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("u")) {
                                    e.prevent_default();
                                    let mut ui = ui;
                                    ui.composer_fmt_open.set(true);
                                } else if ctrl
                                    && matches!(e.key(), Key::Character(ref c) if c.eq_ignore_ascii_case("v"))
                                {
                                    // Thử dán ảnh/file từ clipboard Linux (wl-paste/xclip);
                                    // nếu clipboard chỉ có văn bản thì giữ paste mặc định.
                                    crate::paste_clipboard_media(ui, false);
                                }
                            },
                        }
                    }
                    div { class: "composer-right",
                        if can_send {
                            button {
                                class: "send-btn ready",
                                title: if send_on_enter {
                                    t(lang, "Gửi tin nhắn (Enter)", "Send message (Enter)")
                                } else {
                                    t(lang, "Gửi tin nhắn (Ctrl+Enter)", "Send message (Ctrl+Enter)")
                                },
                                onclick: move |_| crate::send_text_now(ui),
                                Icon { name: "send".to_string(), size: 16 }
                            }
                        } else {
                            button {
                                class: "send-btn like-btn",
                                title: t(lang, "Gửi nhanh Like 👍", "Send quick Like 👍"),
                                onclick: move |_| crate::send_quick_like(ui),
                                Icon { name: "thumbs-up".to_string(), size: 16 }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_mention_query_parses_valid_mentions() {
        assert_eq!(trailing_mention_query("@"), Some((0, "")));
        assert_eq!(trailing_mention_query("@An"), Some((0, "An")));
        assert_eq!(trailing_mention_query("Chào @Tuấn"), Some((6, "Tuấn")));
        assert_eq!(trailing_mention_query("email@domain.com"), None);
        assert_eq!(trailing_mention_query("không có mention"), None);
        assert_eq!(trailing_mention_query("@a\nb"), None);
    }

    #[test]
    fn compile_rich_draft_emits_zalo_utf16_styles_and_lists() {
        let fmt = ComposerFmt {
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            font_size: None,
            color: Some("db342e".into()),
        };
        let (text, styles) = compile_rich_draft("• **Họp** nhanh\n1. Báo cáo ~~cũ~~", &fmt);
        assert_eq!(text, "Họp nhanh\nBáo cáo cũ");
        let arr = styles.expect("styles present").as_array().unwrap().clone();
        // Dòng 1: `c_db342e,lst_1,ind_16` + inline bold cho "Họp" (len=3)
        assert!(arr.iter().any(|s| s["start"] == 0 && s["len"] == 9 && s["st"].as_str().unwrap().contains("lst_1")));
        assert!(arr.iter().any(|s| s["start"] == 0 && s["len"] == 3 && s["st"] == "b"));
        // Dòng 2 bắt đầu tại UTF-16 offset 10 ("Họp nhanh\n"): `lst_2` + inline strike cho "cũ" (start=18, len=2)
        assert!(arr.iter().any(|s| s["start"] == 10 && s["len"] == 10 && s["st"].as_str().unwrap().contains("lst_2")));
        assert!(arr.iter().any(|s| s["start"] == 18 && s["len"] == 2 && s["st"] == "s"));
    }

    #[test]
    fn sticker_suggest_keyword_matches_common_phrases() {
        assert_eq!(sticker_suggest_keyword("ok"), Some("ok"));
        assert_eq!(sticker_suggest_keyword("Cảm ơn nhiều nha"), Some("cảm ơn"));
        assert_eq!(sticker_suggest_keyword("haha buồn cười quá"), Some("cười"));
        assert_eq!(sticker_suggest_keyword("https://zalo.me/ok"), None);
        assert_eq!(sticker_suggest_keyword("@An ok"), None);
    }
}
