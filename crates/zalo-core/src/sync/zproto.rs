//! Bộ thực thi giải mã phiên `sync-v2` trên runtime WebAssembly (`wasmi`).
//!
//! Module wasm được wasm-bindgen sinh ra với một "JS heap" đơn giản; ở đây ta
//! cài lại đúng các import mà đường decrypt dùng tới (Uint8Array/ArrayBuffer,
//! crypto.getRandomValues) để gọi được:
//! - `zprotoEd25519GenerateKeyPair` (ik/ek)
//! - `zprotoSync2DecryptMetadata` (batch metadata → SessionProto)
//! - `zprotoSync2DecryptMessage` (batch tin nhắn)
//!
//! phục vụ quá trình trao đổi khoá và giải mã dữ liệu đồng bộ từ thiết bị di động.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use wasmi::{Caller, Engine, Linker, Memory, Module, Store, TypedFunc};

use crate::error::{Result, ZaloApiError};

const WASM: &[u8] = include_bytes!("../../assets/zproto.wasm");

fn compiled_module() -> Result<&'static (Engine, Module)> {
    static COMPILED: OnceLock<std::result::Result<(Engine, Module), String>> = OnceLock::new();
    let res = COMPILED.get_or_init(|| {
        let engine = Engine::default();
        let module = Module::new(&engine, WASM).map_err(|e| format!("zproto wasm: {e}"))?;
        Ok((engine, module))
    });
    res.as_ref().map_err(|e| ZaloApiError::Crypto(e.clone()))
}

#[derive(Clone, Debug)]
enum Buf {
    /// View trên bộ nhớ wasm.
    Mem,
    Owned(Rc<RefCell<Vec<u8>>>),
}

#[derive(Clone, Debug)]
enum JsVal {
    Undefined,
    #[allow(dead_code)]
    Num(f64),
    Str(String),
    Abuf(Buf),
    U8 { buf: Buf, off: usize, len: usize },
    Mem,
    Crypto,
    Global,
    Window,
    SelfObj,
    PlainObj,
    Array(Rc<RefCell<Vec<JsVal>>>),
    #[allow(dead_code)]
    Other,
}

struct Host {
    heap: Vec<Option<JsVal>>,
    free: Vec<u32>,
    memory: Option<Memory>,
}

impl Host {
    fn new() -> Self {
        Self { heap: Vec::new(), free: Vec::new(), memory: None }
    }
    fn add(&mut self, v: JsVal) -> i32 {
        if let Some(i) = self.free.pop() {
            self.heap[i as usize] = Some(v);
            i as i32
        } else {
            self.heap.push(Some(v));
            (self.heap.len() - 1) as i32
        }
    }
    fn get(&self, i: i32) -> JsVal {
        self.heap
            .get(i as usize)
            .and_then(|v| v.clone())
            .unwrap_or(JsVal::Undefined)
    }
    fn drop_ref(&mut self, i: i32) {
        if i >= 0 && (i as usize) < self.heap.len() {
            self.heap[i as usize] = None;
            self.free.push(i as u32);
        }
    }
}

fn read_mem(caller: &mut Caller<'_, Host>, off: usize, len: usize) -> Vec<u8> {
    let mem = caller.data().memory.expect("wasm memory");
    let mut buf = vec![0u8; len];
    let _ = mem.read(&*caller, off, &mut buf);
    buf
}

fn write_mem(caller: &mut Caller<'_, Host>, off: usize, data: &[u8]) {
    let mem = caller.data().memory.expect("wasm memory");
    let _ = mem.write(&mut *caller, off, data);
}

fn mem_size(caller: &mut Caller<'_, Host>) -> usize {
    let mem = caller.data().memory.expect("wasm memory");
    mem.data(&*caller).len()
}

fn buf_read(caller: &mut Caller<'_, Host>, b: &Buf, off: usize, len: usize) -> Vec<u8> {
    match b {
        Buf::Mem => read_mem(caller, off, len),
        Buf::Owned(v) => {
            let v = v.borrow();
            let mut out = vec![0u8; len];
            let end = (off + len).min(v.len());
            if off < v.len() {
                out[..end - off].copy_from_slice(&v[off..end]);
            }
            out
        }
    }
}

fn buf_write(caller: &mut Caller<'_, Host>, b: &Buf, off: usize, data: &[u8]) {
    match b {
        Buf::Mem => write_mem(caller, off, data),
        Buf::Owned(v) => {
            let mut v = v.borrow_mut();
            if off + data.len() > v.len() {
                v.resize(off + data.len(), 0);
            }
            v[off..off + data.len()].copy_from_slice(data);
        }
    }
}

fn val_bytes(caller: &mut Caller<'_, Host>, v: &JsVal) -> Vec<u8> {
    match v {
        JsVal::U8 { buf, off, len } => buf_read(caller, buf, *off, *len),
        JsVal::Abuf(b) => {
            let len = match b {
                Buf::Mem => mem_size(caller),
                Buf::Owned(v) => v.borrow().len(),
            };
            buf_read(caller, b, 0, len)
        }
        _ => Vec::new(),
    }
}

fn val_set(caller: &mut Caller<'_, Host>, dst: &JsVal, src: &JsVal, off: usize) {
    let data = val_bytes(caller, src);
    if let JsVal::U8 { buf, off: doff, .. } = dst {
        buf_write(caller, buf, doff + off, &data);
    }
}

fn fill_random(caller: &mut Caller<'_, Host>, arr: i32) {
    let v = caller.data().get(arr);
    if let JsVal::U8 { len, .. } = &v {
        let mut data = vec![0u8; *len];
        let _ = getrandom::fill(&mut data);
        let src = JsVal::U8 { buf: Buf::Owned(Rc::new(RefCell::new(data))), off: 0, len: *len };
        val_set(caller, &v, &src, 0);
    }
}

/// Kết quả tạo khoá: public 33 byte (0x05 || X25519), private 32 byte.
#[derive(Debug, Clone)]
pub struct Keypair {
    pub public_key: Vec<u8>,
    pub private_key: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct MetaDecrypted {
    pub plaintext: Vec<u8>,
    pub session_record: Vec<u8>,
    pub sender_identity: Vec<u8>,
    pub session_id: String,
}

struct Funcs {
    malloc: TypedFunc<(i32, i32), i32>,
    stack_ptr: TypedFunc<i32, i32>,
    keygen: TypedFunc<i32, ()>,
    kp_pub: TypedFunc<i32, i32>,
    kp_priv: TypedFunc<i32, i32>,
    kp_free: TypedFunc<(i32, i32), ()>,
    decrypt_meta: TypedFunc<(i32, i32, i32, i32, i32, i32, i32, i32, i32, i32, i32), ()>,
    md_plain: TypedFunc<i32, i32>,
    md_sid: TypedFunc<i32, i32>,
    md_ident: TypedFunc<i32, i32>,
    md_record: TypedFunc<i32, i32>,
    md_free: TypedFunc<(i32, i32), ()>,
    decrypt_msg: TypedFunc<(i32, i32, i32, i32, i32), ()>,
    msg_plain: TypedFunc<i32, i32>,
    msg_free: TypedFunc<(i32, i32), ()>,
}

pub struct Zproto {
    store: Store<Host>,
    funcs: Funcs,
}

impl Zproto {
    pub fn new() -> Result<Self> {
        let (engine, module) = compiled_module()?;
        let mut store = Store::new(engine, Host::new());
        let mut linker = Linker::new(engine);

        fn imp<P, A, F>(linker: &mut Linker<Host>, name: &'static str, f: F) -> Result<()>
        where
            F: wasmi::IntoFunc<Host, P, A>,
        {
            linker
                .func_wrap("wbg", name, f)
                .map_err(|e| ZaloApiError::Crypto(format!("link {name}: {e}")))?;
            Ok(())
        }

        imp(&mut linker, "__wbindgen_object_drop_ref", |mut c: Caller<'_, Host>, i: i32| { c.data_mut().drop_ref(i); })?;
        imp(&mut linker, "__wbg_new_405e22f390576ce2", |mut c: Caller<'_, Host>| -> i32 { c.data_mut().add(JsVal::PlainObj) })?;
        imp(&mut linker, "__wbg_set_3f1d0b984ed272ed", |_c: Caller<'_, Host>, _a: i32, _b: i32, _s: i32| {})?;
        imp(&mut linker, "__wbindgen_string_new", |mut c: Caller<'_, Host>, p: i32, l: i32| -> i32 {
            let s = String::from_utf8_lossy(&read_mem(&mut c, p as usize, l as usize)).to_string();
            c.data_mut().add(JsVal::Str(s))
        })?;
        imp(&mut linker, "__wbindgen_number_new", |mut c: Caller<'_, Host>, n: f64| -> i32 { c.data_mut().add(JsVal::Num(n)) })?;
        imp(&mut linker, "__wbg_new_78feb108b6472713", |mut c: Caller<'_, Host>| -> i32 {
            c.data_mut().add(JsVal::Array(Rc::new(RefCell::new(Vec::new()))))
        })?;
        imp(&mut linker, "__wbg_push_737cfc8c1432c2c6", |c: Caller<'_, Host>, a: i32, v: i32| -> i32 {
            let val = c.data().get(v);
            if let JsVal::Array(items) = c.data().get(a) {
                let mut items = items.borrow_mut();
                items.push(val);
                items.len() as i32
            } else {
                0
            }
        })?;
        imp(&mut linker, "__wbg_apply_36be6a55257c99bf", |mut c: Caller<'_, Host>, _f: i32, _t: i32, _a: i32| -> i32 {
            c.data_mut().add(JsVal::Undefined)
        })?;
        imp(&mut linker, "__wbindgen_memory", |mut c: Caller<'_, Host>| -> i32 { c.data_mut().add(JsVal::Mem) })?;
        imp(&mut linker, "__wbg_buffer_609cc3eee51ed158", |mut c: Caller<'_, Host>, e: i32| -> i32 {
            let ab = match c.data().get(e) {
                JsVal::U8 { buf, .. } => JsVal::Abuf(buf),
                JsVal::Abuf(b) => JsVal::Abuf(b),
                JsVal::Mem => JsVal::Abuf(Buf::Mem),
                _ => JsVal::Undefined,
            };
            c.data_mut().add(ab)
        })?;
        imp(&mut linker, "__wbg_newwithbyteoffsetandlength_d97e637ebe145a9a", |mut c: Caller<'_, Host>, e: i32, o: i32, l: i32| -> i32 {
            let buf = match c.data().get(e) {
                JsVal::Abuf(b) => Some(b),
                JsVal::Mem => Some(Buf::Mem),
                JsVal::U8 { buf, .. } => Some(buf),
                _ => None,
            };
            let u = match buf {
                Some(buf) => JsVal::U8 { buf, off: o as u32 as usize, len: l as u32 as usize },
                None => JsVal::Undefined,
            };
            c.data_mut().add(u)
        })?;
        imp(&mut linker, "__wbg_new_a12002a7f91c75be", |mut c: Caller<'_, Host>, e: i32| -> i32 {
            // new Uint8Array(x): copy nếu x là Uint8Array, view nếu là ArrayBuffer/memory.
            let v = c.data().get(e);
            let u = match v {
                JsVal::U8 { .. } => {
                    let bytes = val_bytes(&mut c, &v);
                    let n = bytes.len();
                    JsVal::U8 { buf: Buf::Owned(Rc::new(RefCell::new(bytes))), off: 0, len: n }
                }
                JsVal::Abuf(b) => {
                    let len = match &b {
                        Buf::Mem => mem_size(&mut c),
                        Buf::Owned(v) => v.borrow().len(),
                    };
                    JsVal::U8 { buf: b, off: 0, len }
                }
                JsVal::Mem => JsVal::U8 { buf: Buf::Mem, off: 0, len: mem_size(&mut c) },
                _ => JsVal::Undefined,
            };
            c.data_mut().add(u)
        })?;
        imp(&mut linker, "__wbg_new_8a6f238a6ece86ea", |mut c: Caller<'_, Host>| -> i32 { c.data_mut().add(JsVal::PlainObj) })?;
        imp(&mut linker, "__wbg_stack_0ed75d68575b0f3c", |_c: Caller<'_, Host>, _a: i32, _b: i32| {})?;
        imp(&mut linker, "__wbg_error_7534b8e9a36f1ab4", |_c: Caller<'_, Host>, _a: i32, _b: i32| {})?;
        imp(&mut linker, "__wbindgen_object_clone_ref", |mut c: Caller<'_, Host>, e: i32| -> i32 {
            let v = c.data().get(e);
            c.data_mut().add(v)
        })?;
        imp(&mut linker, "__wbg_crypto_ed58b8e10a292839", |mut c: Caller<'_, Host>, _e: i32| -> i32 { c.data_mut().add(JsVal::Crypto) })?;
        imp(&mut linker, "__wbindgen_is_object", |c: Caller<'_, Host>, e: i32| -> i32 {
            let b = matches!(
                c.data().get(e),
                JsVal::Abuf(_)
                    | JsVal::U8 { .. }
                    | JsVal::PlainObj
                    | JsVal::Array(_)
                    | JsVal::Global
                    | JsVal::Crypto
                    | JsVal::Window
                    | JsVal::SelfObj
                    | JsVal::Mem
            );
            b as i32
        })?;
        imp(&mut linker, "__wbg_process_5c1d670bc53614b8", |mut c: Caller<'_, Host>, _e: i32| -> i32 { c.data_mut().add(JsVal::Undefined) })?;
        imp(&mut linker, "__wbg_versions_c71aa1626a93e0a1", |mut c: Caller<'_, Host>, _e: i32| -> i32 { c.data_mut().add(JsVal::Undefined) })?;
        imp(&mut linker, "__wbg_node_02999533c4ea02e3", |mut c: Caller<'_, Host>, _e: i32| -> i32 { c.data_mut().add(JsVal::Undefined) })?;
        imp(&mut linker, "__wbindgen_is_string", |c: Caller<'_, Host>, e: i32| -> i32 { matches!(c.data().get(e), JsVal::Str(_)) as i32 })?;
        imp(&mut linker, "__wbg_require_79b1e9274cde3c87", |mut c: Caller<'_, Host>| -> i32 { c.data_mut().add(JsVal::Undefined) })?;
        imp(&mut linker, "__wbindgen_is_function", |c: Caller<'_, Host>, e: i32| -> i32 { matches!(c.data().get(e), JsVal::Other) as i32 })?;
        imp(&mut linker, "__wbg_call_7cccdd69e0791ae2", |mut c: Caller<'_, Host>, _f: i32, _t: i32, _a: i32| -> i32 {
            c.data_mut().add(JsVal::Undefined)
        })?;
        imp(&mut linker, "__wbg_msCrypto_0a36e2ec3a343d26", |mut c: Caller<'_, Host>, _e: i32| -> i32 { c.data_mut().add(JsVal::Undefined) })?;
        imp(&mut linker, "__wbg_newwithlength_a381634e90c276d4", |mut c: Caller<'_, Host>, l: i32| -> i32 {
            let n = l as u32 as usize;
            c.data_mut().add(JsVal::U8 {
                buf: Buf::Owned(Rc::new(RefCell::new(vec![0u8; n]))),
                off: 0,
                len: n,
            })
        })?;
        imp(&mut linker, "__wbindgen_is_undefined", |c: Caller<'_, Host>, e: i32| -> i32 { matches!(c.data().get(e), JsVal::Undefined) as i32 })?;
        imp(&mut linker, "__wbg_newnoargs_105ed471475aaf50", |mut c: Caller<'_, Host>, _a: i32, _b: i32| -> i32 {
            c.data_mut().add(JsVal::PlainObj)
        })?;
        imp(&mut linker, "__wbg_call_672a4d21634d4a24", |mut c: Caller<'_, Host>, _f: i32, _t: i32| -> i32 { c.data_mut().add(JsVal::Undefined) })?;
        imp(&mut linker, "__wbg_static_accessor_GLOBAL_88a902d13a557d07", |mut c: Caller<'_, Host>| -> i32 { c.data_mut().add(JsVal::Global) })?;
        imp(&mut linker, "__wbg_static_accessor_GLOBAL_THIS_56578be7e9f832b0", |mut c: Caller<'_, Host>| -> i32 { c.data_mut().add(JsVal::Global) })?;
        imp(&mut linker, "__wbg_static_accessor_WINDOW_5de37043a91a9c40", |mut c: Caller<'_, Host>| -> i32 { c.data_mut().add(JsVal::Window) })?;
        imp(&mut linker, "__wbg_static_accessor_SELF_37c5d418e4bf5819", |mut c: Caller<'_, Host>| -> i32 { c.data_mut().add(JsVal::SelfObj) })?;
        imp(&mut linker, "__wbindgen_throw", |mut c: Caller<'_, Host>, p: i32, l: i32| {
            let s = String::from_utf8_lossy(&read_mem(&mut c, p as usize, l as usize)).to_string();
            let _ = s;
        })?;
        imp(&mut linker, "__wbg_randomFillSync_ab2cfe79ebbf2740", |mut c: Caller<'_, Host>, _o: i32, arr: i32| { fill_random(&mut c, arr) })?;
        imp(&mut linker, "__wbg_subarray_aa9065fa9dc5df96", |mut c: Caller<'_, Host>, e: i32, t: i32, s: i32| -> i32 {
            if let JsVal::U8 { buf, off, len } = c.data().get(e) {
                let len_i = len as i64;
                let mut begin = t as i64;
                let mut end = s as i64;
                if begin < 0 {
                    begin += len_i;
                }
                if end < 0 {
                    end += len_i;
                }
                let begin = begin.clamp(0, len_i) as usize;
                let end = end.clamp(begin as i64, len_i) as usize;
                c.data_mut().add(JsVal::U8 { buf, off: off + begin, len: end - begin })
            } else {
                c.data_mut().add(JsVal::Undefined)
            }
        })?;
        imp(&mut linker, "__wbg_getRandomValues_bcb4912f16000dc4", |mut c: Caller<'_, Host>, _crypto: i32, arr: i32| { fill_random(&mut c, arr) })?;
        imp(&mut linker, "__wbg_set_65595bdd868b3009", |mut c: Caller<'_, Host>, d: i32, s: i32, o: i32| {
            let dv = c.data().get(d);
            let sv = c.data().get(s);
            val_set(&mut c, &dv, &sv, o as u32 as usize);
        })?;

        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| ZaloApiError::Crypto(format!("zproto instantiate: {e}")))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| ZaloApiError::Crypto("zproto thiếu memory".into()))?;
        store.data_mut().memory = Some(memory);

        let f = |name: &str| {
            ZaloApiError::Crypto(format!("zproto thiếu export {name}"))
        };
        let funcs = Funcs {
            malloc: instance
                .get_typed_func::<(i32, i32), i32>(&store, "__wbindgen_export_2")
                .map_err(|_| f("malloc"))?,
            stack_ptr: instance
                .get_typed_func::<i32, i32>(&store, "__wbindgen_add_to_stack_pointer")
                .map_err(|_| f("stack"))?,
            keygen: instance
                .get_typed_func::<i32, ()>(&store, "zprotoEd25519GenerateKeyPair")
                .map_err(|_| f("keygen"))?,
            kp_pub: instance
                .get_typed_func::<i32, i32>(&store, "zprotoed25519keypair_publicKey")
                .map_err(|_| f("kp_pub"))?,
            kp_priv: instance
                .get_typed_func::<i32, i32>(&store, "zprotoed25519keypair_privateKey")
                .map_err(|_| f("kp_priv"))?,
            kp_free: instance
                .get_typed_func::<(i32, i32), ()>(&store, "__wbg_zprotoed25519keypair_free")
                .map_err(|_| f("kp_free"))?,
            decrypt_meta: instance
                .get_typed_func::<(i32, i32, i32, i32, i32, i32, i32, i32, i32, i32, i32), ()>(
                    &store,
                    "zprotoSync2DecryptMetadata",
                )
                .map_err(|_| f("decrypt_meta"))?,
            md_plain: instance
                .get_typed_func::<i32, i32>(&store, "zprotosyncmetadatadecrypted_plaintext")
                .map_err(|_| f("md_plain"))?,
            md_sid: instance
                .get_typed_func::<i32, i32>(&store, "zprotosyncmetadatadecrypted_sessionId")
                .map_err(|_| f("md_sid"))?,
            md_ident: instance
                .get_typed_func::<i32, i32>(&store, "zprotosyncmetadatadecrypted_senderIdentity")
                .map_err(|_| f("md_ident"))?,
            md_record: instance
                .get_typed_func::<i32, i32>(&store, "zprotosyncmetadatadecrypted_sessionRecord")
                .map_err(|_| f("md_record"))?,
            md_free: instance
                .get_typed_func::<(i32, i32), ()>(&store, "__wbg_zprotosyncmetadatadecrypted_free")
                .map_err(|_| f("md_free"))?,
            decrypt_msg: instance
                .get_typed_func::<(i32, i32, i32, i32, i32), ()>(&store, "zprotoSync2DecryptMessage")
                .map_err(|_| f("decrypt_msg"))?,
            msg_plain: instance
                .get_typed_func::<i32, i32>(&store, "zprotosyncmessagedecrypted_plaintext")
                .map_err(|_| f("msg_plain"))?,
            msg_free: instance
                .get_typed_func::<(i32, i32), ()>(&store, "__wbg_zprotosyncmessagedecrypted_free")
                .map_err(|_| f("msg_free"))?,
        };
        Ok(Self { store, funcs })
    }

    fn put(&mut self, data: &[u8]) -> Result<i32> {
        let p = self
            .funcs
            .malloc
            .call(&mut self.store, (data.len() as i32, 1))
            .map_err(|e| ZaloApiError::Crypto(format!("zproto malloc: {e}")))?;
        let mem = self.store.data().memory.expect("wasm memory");
        mem.write(&mut self.store, p as usize, data)
            .map_err(|e| ZaloApiError::Crypto(format!("zproto write: {e}")))?;
        Ok(p)
    }

    fn take_ret(&mut self, sp: i32) -> Result<i32> {
        let mem = self.store.data().memory.expect("wasm memory");
        let mut buf = [0u8; 12];
        mem.read(&mut self.store, sp as usize, &mut buf)
            .map_err(|e| ZaloApiError::Crypto(format!("zproto ret: {e}")))?;
        let v = i32::from_le_bytes(buf[0..4].try_into().unwrap());
        let err = i32::from_le_bytes(buf[8..12].try_into().unwrap());
        if err != 0 {
            let msg = match self.store.data().get(err) {
                JsVal::Str(s) => s,
                other => format!("{other:?}"),
            };
            return Err(ZaloApiError::Crypto(format!("zproto: {msg}")));
        }
        Ok(v)
    }

    fn get_bytes(&mut self, idx: i32) -> Vec<u8> {
        let val = self.store.data().get(idx);
        self.store.data_mut().drop_ref(idx);
        match val {
            JsVal::U8 { buf, off, len } => {
                let mem = self.store.data().memory.expect("wasm memory");
                match buf {
                    Buf::Mem => {
                        let mut out = vec![0u8; len];
                        let _ = mem.read(&self.store, off, &mut out);
                        out
                    }
                    Buf::Owned(v) => v.borrow()[off..off + len].to_vec(),
                }
            }
            JsVal::Str(s) => s.into_bytes(),
            _ => Vec::new(),
        }
    }

    fn get_str(&mut self, idx: i32) -> String {
        String::from_utf8_lossy(&self.get_bytes(idx)).to_string()
    }

    pub fn keypair(&mut self) -> Result<Keypair> {
        let sp = self
            .funcs
            .stack_ptr
            .call(&mut self.store, -16)
            .map_err(|e| ZaloApiError::Crypto(format!("zproto stack: {e}")))?;
        self.funcs
            .keygen
            .call(&mut self.store, sp)
            .map_err(|e| ZaloApiError::Crypto(format!("zproto keygen: {e}")))?;
        let handle = self.take_ret(sp)?;
        let _ = self.funcs.stack_ptr.call(&mut self.store, 16);
        let pub_idx = self.funcs.kp_pub.call(&mut self.store, handle).unwrap_or(-1);
        let priv_idx = self.funcs.kp_priv.call(&mut self.store, handle).unwrap_or(-1);
        let public_key = self.get_bytes(pub_idx);
        let private_key = self.get_bytes(priv_idx);
        let _ = self.funcs.kp_free.call(&mut self.store, (handle, 0));
        Ok(Keypair { public_key, private_key })
    }

    pub fn decrypt_metadata(
        &mut self,
        cipher: &[u8],
        ik_pub: &[u8],
        ik_priv: &[u8],
        ek_priv: &[u8],
    ) -> Result<MetaDecrypted> {
        let (p1, p2, p3, p4) = (
            self.put(cipher)?,
            self.put(ik_pub)?,
            self.put(ik_priv)?,
            self.put(ek_priv)?,
        );
        let sp = self.funcs.stack_ptr.call(&mut self.store, -16).unwrap();
        self.funcs
            .decrypt_meta
            .call(
                &mut self.store,
                (
                    sp,
                    p1,
                    cipher.len() as i32,
                    p2,
                    ik_pub.len() as i32,
                    p3,
                    ik_priv.len() as i32,
                    p4,
                    ek_priv.len() as i32,
                    0,
                    0,
                ),
            )
            .map_err(|e| ZaloApiError::Crypto(format!("zproto decrypt meta: {e}")))?;
        let handle = self.take_ret(sp)?;
        let _ = self.funcs.stack_ptr.call(&mut self.store, 16);
        let plain_idx = self.funcs.md_plain.call(&mut self.store, handle).unwrap_or(-1);
        let sid_idx = self.funcs.md_sid.call(&mut self.store, handle).unwrap_or(-1);
        let ident_idx = self.funcs.md_ident.call(&mut self.store, handle).unwrap_or(-1);
        let rec_idx = self.funcs.md_record.call(&mut self.store, handle).unwrap_or(-1);
        let plaintext = self.get_bytes(plain_idx);
        let session_id = self.get_str(sid_idx);
        let sender_identity = self.get_bytes(ident_idx);
        let session_record = self.get_bytes(rec_idx);
        let _ = self.funcs.md_free.call(&mut self.store, (handle, 0));
        Ok(MetaDecrypted { plaintext, session_record, sender_identity, session_id })
    }

    pub fn decrypt_message(&mut self, cipher: &[u8], record: &[u8]) -> Result<Vec<u8>> {
        let (p1, p2) = (self.put(cipher)?, self.put(record)?);
        let sp = self.funcs.stack_ptr.call(&mut self.store, -16).unwrap();
        self.funcs
            .decrypt_msg
            .call(
                &mut self.store,
                (sp, p1, cipher.len() as i32, p2, record.len() as i32),
            )
            .map_err(|e| ZaloApiError::Crypto(format!("zproto decrypt msg: {e}")))?;
        let handle = self.take_ret(sp)?;
        let _ = self.funcs.stack_ptr.call(&mut self.store, 16);
        let idx = self.funcs.msg_plain.call(&mut self.store, handle).unwrap_or(-1);
        let out = self.get_bytes(idx);
        let _ = self.funcs.msg_free.call(&mut self.store, (handle, 0));
        Ok(out)
    }
}
