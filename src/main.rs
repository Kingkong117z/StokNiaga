#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use slint::{Image, ModelRc, VecModel};
use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

slint::include_modules!();

const MAX_PHOTOS: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Product {
    id: String,
    nama: String,
    kategori: String,
    stok: i32,
    harga_modal: i32,
    harga_jual: i32,
    #[serde(default)]
    deskripsi: String,
    #[serde(default)]
    link_beli: String,
    #[serde(default)]
    foto: String,
    #[serde(default)]
    fotos: Vec<String>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
}

impl Product {
    fn all_fotos(&self) -> Vec<String> {
        if !self.fotos.is_empty() {
            self.fotos.iter().take(MAX_PHOTOS).cloned().collect()
        } else if !self.foto.is_empty() {
            vec![self.foto.clone()]
        } else {
            Vec::new()
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Store {
    products: Vec<Product>,
    total_untung_terjual: i32,
}

enum PendingPhoto {
    Existing(String),
    File(PathBuf),
    Raw { bytes: Vec<u8>, ext: String },
    Rgba { width: u32, height: u32, bytes: Vec<u8> },
}

// Konversi waktu sistem ke DD/MM/YYYY HH:MM (WIB / UTC+7) tanpa crate tambahan
fn now_wib() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + 7 * 3600;
    let days = secs.div_euclid(86400);
    let day_secs = secs.rem_euclid(86400);
    let hour = day_secs / 3600;
    let minute = (day_secs % 3600) / 60;

    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{d:02}/{m:02}/{year:04} {hour:02}:{minute:02}")
}

fn fmt_rp(n: i32) -> String {
    let neg = n < 0;
    let digits = (n as i64).abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    let formatted: String = out.chars().rev().collect();
    if neg { format!("-{formatted}") } else { formatted }
}

fn parse_rp(s: &str) -> i32 {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse::<i32>().unwrap_or(0)
}

fn unit_modal(input_modal: i32, stok: i32, is_total: bool) -> i32 {
    if is_total && stok > 0 {
        input_modal / stok
    } else {
        input_modal
    }
}

fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn store_path() -> PathBuf {
    app_dir().join("data").join("stokniaga.json")
}

fn load_store(path: &Path) -> Store {
    let Ok(raw) = fs::read_to_string(path) else {
        return Store::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_store(path: &Path, store: &Store) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Gagal buat folder data: {e}"))?;
    }
    let json = serde_json::to_string_pretty(store).map_err(|e| format!("Gagal serialize: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Gagal simpan file: {e}"))
}

fn save_pending_photo(photo: PendingPhoto, id: &str, idx: usize) -> Result<String, String> {
    let dir = app_dir().join("images");
    fs::create_dir_all(&dir).map_err(|e| format!("Gagal buat folder images: {e}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    match photo {
        PendingPhoto::Existing(rel) => Ok(rel),
        PendingPhoto::File(src) => {
            let ext = src
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("png")
                .to_lowercase();
            let rel = format!("images/{id}-{idx}-{stamp}.{ext}");
            fs::copy(&src, app_dir().join(&rel)).map_err(|e| format!("Gagal salin foto: {e}"))?;
            Ok(rel)
        }
        PendingPhoto::Raw { bytes, ext } => {
            let rel = format!("images/{id}-{idx}-{stamp}.{ext}");
            fs::write(app_dir().join(&rel), bytes).map_err(|e| format!("Gagal simpan foto URL: {e}"))?;
            Ok(rel)
        }
        PendingPhoto::Rgba { width, height, bytes } => {
            let img = image::RgbaImage::from_raw(width, height, bytes)
                .ok_or_else(|| "Data gambar clipboard tidak valid.".to_string())?;
            let rel = format!("images/{id}-{idx}-{stamp}.png");
            img.save(app_dir().join(&rel)).map_err(|e| format!("Gagal simpan foto paste: {e}"))?;
            Ok(rel)
        }
    }
}

fn guess_ext_from_url_or_type(url: &str, content_type: &str) -> String {
    let ct = content_type.to_lowercase();
    if ct.contains("png") { return "png".into(); }
    if ct.contains("webp") { return "webp".into(); }
    if ct.contains("jpeg") || ct.contains("jpg") { return "jpg".into(); }
    let clean = url.split('?').next().unwrap_or(url).to_lowercase();
    for ext in ["png", "jpg", "jpeg", "webp"] {
        if clean.ends_with(&format!(".{ext}")) {
            return ext.into();
        }
    }
    "jpg".into()
}

fn empty_item_row() -> ItemRow {
    ItemRow {
        id: "".into(),
        nama: "".into(),
        kategori: "".into(),
        stok: 0,
        harga_jual_fmt: "0".into(),
        harga_modal_fmt: "0".into(),
        untung_fmt: "0".into(),
        untung_negatif: false,
        deskripsi: "".into(),
        link_beli: "".into(),
        created_at: "-".into(),
        updated_at: "-".into(),
        foto1: Image::default(),
        foto2: Image::default(),
        foto3: Image::default(),
        foto_count: 0,
    }
}

fn refresh_ui(ui: &AppWindow, store: &Store, query: &str) {
    let base = app_dir();
    let q = query.trim().to_lowercase();
    let items: Vec<ItemRow> = store
        .products
        .iter()
        .filter(|p| {
            q.is_empty()
                || p.nama.to_lowercase().contains(&q)
                || p.kategori.to_lowercase().contains(&q)
                || p.deskripsi.to_lowercase().contains(&q)
                || p.link_beli.to_lowercase().contains(&q)
        })
        .map(|p| {
            let loaded: Vec<Image> = p
                .all_fotos()
                .iter()
                .filter_map(|rel| Image::load_from_path(&base.join(rel)).ok())
                .collect();
            let untung = p.harga_jual - p.harga_modal;
            let created = if p.created_at.is_empty() { "-" } else { p.created_at.as_str() };
            let updated = if p.updated_at.is_empty() { "-" } else { p.updated_at.as_str() };
            ItemRow {
                id: p.id.clone().into(),
                nama: p.nama.clone().into(),
                kategori: p.kategori.clone().into(),
                stok: p.stok,
                harga_jual_fmt: fmt_rp(p.harga_jual).into(),
                harga_modal_fmt: fmt_rp(p.harga_modal).into(),
                untung_fmt: fmt_rp(untung).into(),
                untung_negatif: untung < 0,
                deskripsi: p.deskripsi.clone().into(),
                link_beli: p.link_beli.clone().into(),
                created_at: created.into(),
                updated_at: updated.into(),
                foto_count: loaded.len() as i32,
                foto1: loaded.first().cloned().unwrap_or_default(),
                foto2: loaded.get(1).cloned().unwrap_or_default(),
                foto3: loaded.get(2).cloned().unwrap_or_default(),
            }
        })
        .collect();

    let grid_rows: Vec<GridRow> = items
        .chunks(3)
        .map(|chunk| GridRow {
            c0: chunk.first().cloned().unwrap_or_else(empty_item_row),
            c1: chunk.get(1).cloned().unwrap_or_else(empty_item_row),
            c2: chunk.get(2).cloned().unwrap_or_else(empty_item_row),
            count: chunk.len() as i32,
        })
        .collect();

    let total_stok: i32 = store.products.iter().map(|p| p.stok).sum();
    ui.set_grid_rows(ModelRc::from(Rc::new(VecModel::from(grid_rows))));
    ui.set_total_item(fmt_rp(store.products.len() as i32).into());
    ui.set_total_stok(fmt_rp(total_stok).into());
    ui.set_total_untung_fmt(fmt_rp(store.total_untung_terjual).into());
}

fn sell_qty_item(store: &mut Store, id: &str, qty: i32) -> Result<i32, String> {
    if qty <= 0 {
        return Err("Jumlah terjual minimal 1.".into());
    }
    let Some(p) = store.products.iter_mut().find(|p| p.id == id) else {
        return Err("Item tidak ditemukan.".into());
    };
    if p.stok <= 0 {
        return Err("Stok habis.".into());
    }
    if qty > p.stok {
        return Err(format!("Stok tidak cukup (tersisa {}).", p.stok));
    }
    p.stok -= qty;
    p.updated_at = now_wib();
    store.total_untung_terjual += (p.harga_jual - p.harga_modal) * qty;
    Ok(qty)
}

fn reset_form(ui: &AppWindow, editing_id: &Rc<RefCell<Option<String>>>, pending: &Rc<RefCell<Vec<PendingPhoto>>>) {
    *editing_id.borrow_mut() = None;
    pending.borrow_mut().clear();
    ui.set_is_editing(false);
    ui.set_f_nama("".into());
    ui.set_f_kategori("Barang".into());
    ui.set_f_stok("1".into());
    ui.set_f_modal("0".into());
    ui.set_f_modal_is_total(false);
    ui.set_f_jual("0".into());
    ui.set_f_deskripsi("".into());
    ui.set_f_link_beli("".into());
    ui.set_f_foto_url("".into());
    ui.set_f_foto_label(format!("0/{MAX_PHOTOS} foto").into());
}

fn update_preview(ui: &AppWindow, title: &str, paths: &[String], idx: usize) {
    if paths.is_empty() {
        ui.set_preview_open(false);
        return;
    }
    let safe_idx = idx % paths.len();
    let base = app_dir();
    if let Ok(img) = Image::load_from_path(&base.join(&paths[safe_idx])) {
        ui.set_preview_title(title.into());
        ui.set_preview_image(img);
        ui.set_preview_index(safe_idx as i32);
        ui.set_preview_total(paths.len() as i32);
        ui.set_preview_open(true);
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let path = store_path();
    let store = Rc::new(RefCell::new(load_store(&path)));
    let pending: Rc<RefCell<Vec<PendingPhoto>>> = Rc::new(RefCell::new(Vec::new()));
    let editing_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let selling_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let preview_state: Rc<RefCell<(String, Vec<String>, usize)>> =
        Rc::new(RefCell::new((String::new(), Vec::new(), 0)));

    refresh_ui(&ui, &store.borrow(), "");
    ui.set_status(format!("Data: {}", path.display()).into());

    // Format ribuan otomatis
    {
        let ui_w = ui.as_weak();
        ui.on_format_modal(move |t| {
            if let Some(ui) = ui_w.upgrade() {
                let s = fmt_rp(parse_rp(t.as_str()));
                if t.as_str() != s { ui.set_f_modal(s.into()); }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_format_jual(move |t| {
            if let Some(ui) = ui_w.upgrade() {
                let s = fmt_rp(parse_rp(t.as_str()));
                if t.as_str() != s { ui.set_f_jual(s.into()); }
            }
        });
    }

    // Cari
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        ui.on_search_changed(move |q| {
            if let Some(ui) = ui_w.upgrade() {
                refresh_ui(&ui, &store.borrow(), q.as_str());
            }
        });
    }

    // Upload foto
    {
        let ui_w = ui.as_weak();
        let pending = pending.clone();
        ui.on_pick_photo(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut list = pending.borrow_mut();
            if list.len() >= MAX_PHOTOS {
                ui.set_status("Maksimal 3 foto per item.".into());
                return;
            }
            if let Some(files) = rfd::FileDialog::new()
                .add_filter("Gambar", &["png", "jpg", "jpeg", "webp"])
                .pick_files()
            {
                for file in files {
                    if list.len() >= MAX_PHOTOS { break; }
                    list.push(PendingPhoto::File(file));
                }
                ui.set_f_foto_label(format!("{}/{MAX_PHOTOS} foto", list.len()).into());
            }
        });
    }

    // Paste foto dari clipboard
    {
        let ui_w = ui.as_weak();
        let pending = pending.clone();
        ui.on_paste_photo(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut list = pending.borrow_mut();
            if list.len() >= MAX_PHOTOS {
                ui.set_status("Maksimal 3 foto per item.".into());
                return;
            }
            match arboard::Clipboard::new().and_then(|mut cb| cb.get_image()) {
                Ok(img) => {
                    list.push(PendingPhoto::Rgba {
                        width: img.width as u32,
                        height: img.height as u32,
                        bytes: img.bytes.into_owned(),
                    });
                    ui.set_f_foto_label(format!("{}/{MAX_PHOTOS} foto", list.len()).into());
                    ui.set_status("Gambar di-paste dari clipboard.".into());
                }
                Err(_) => ui.set_status("Tidak ada gambar di clipboard.".into()),
            }
        });
    }

    // Ambil foto dari URL
    {
        let ui_w = ui.as_weak();
        let pending = pending.clone();
        ui.on_fetch_photo_url(move |url| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut list = pending.borrow_mut();
            if list.len() >= MAX_PHOTOS {
                ui.set_status("Maksimal 3 foto per item.".into());
                return;
            }
            let u = url.trim();
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                ui.set_status("URL harus diawali http:// atau https://".into());
                return;
            }
            match ureq::get(u).call() {
                Ok(resp) => {
                    let ext = guess_ext_from_url_or_type(u, resp.content_type());
                    let mut bytes = Vec::new();
                    if resp.into_reader().take(10 * 1024 * 1024).read_to_end(&mut bytes).is_ok() && !bytes.is_empty() {
                        list.push(PendingPhoto::Raw { bytes, ext });
                        ui.set_f_foto_url("".into());
                        ui.set_f_foto_label(format!("{}/{MAX_PHOTOS} foto", list.len()).into());
                        ui.set_status("Gambar URL berhasil diambil.".into());
                    } else {
                        ui.set_status("Gagal membaca data gambar dari URL.".into());
                    }
                }
                Err(e) => ui.set_status(format!("Gagal unduh URL: {e}").into()),
            }
        });
    }

    // Reset foto pending
    {
        let ui_w = ui.as_weak();
        let pending = pending.clone();
        ui.on_clear_photos(move || {
            pending.borrow_mut().clear();
            if let Some(ui) = ui_w.upgrade() {
                ui.set_f_foto_label(format!("0/{MAX_PHOTOS} foto").into());
            }
        });
    }

    // Muat ulang
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        ui.on_reload_data(move || {
            if let Some(ui) = ui_w.upgrade() {
                *store.borrow_mut() = load_store(&path);
                let q = ui.get_query();
                refresh_ui(&ui, &store.borrow(), q.as_str());
                ui.set_status("Data dimuat ulang.".into());
            }
        });
    }

    // Mulai Edit item
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let editing_id = editing_id.clone();
        let pending = pending.clone();
        ui.on_start_edit(move |id| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(p) = st.products.iter().find(|p| p.id == id.as_str()) {
                *editing_id.borrow_mut() = Some(p.id.clone());
                let mut plist = pending.borrow_mut();
                plist.clear();
                for rel in p.all_fotos() {
                    plist.push(PendingPhoto::Existing(rel));
                }
                ui.set_is_editing(true);
                ui.set_f_nama(p.nama.clone().into());
                ui.set_f_kategori(p.kategori.clone().into());
                ui.set_f_stok(p.stok.to_string().into());
                ui.set_f_modal(fmt_rp(p.harga_modal).into());
                ui.set_f_modal_is_total(false);
                ui.set_f_jual(fmt_rp(p.harga_jual).into());
                ui.set_f_deskripsi(p.deskripsi.clone().into());
                ui.set_f_link_beli(p.link_beli.clone().into());
                ui.set_f_foto_url("".into());
                ui.set_f_foto_label(format!("{}/{MAX_PHOTOS} foto", plist.len()).into());
                ui.set_status(format!("Mode edit: {}", p.nama).into());
            }
        });
    }

    // Batal Edit
    {
        let ui_w = ui.as_weak();
        let editing_id = editing_id.clone();
        let pending = pending.clone();
        ui.on_cancel_edit(move || {
            if let Some(ui) = ui_w.upgrade() {
                reset_form(&ui, &editing_id, &pending);
                ui.set_status("Edit dibatalkan.".into());
            }
        });
    }

    // Simpan item baru / hasil edit
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let pending = pending.clone();
        let editing_id = editing_id.clone();
        ui.on_save_item(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let nama = ui.get_f_nama().trim().to_string();
            if nama.is_empty() {
                ui.set_status("Nama item tidak boleh kosong.".into());
                return;
            }
            let kategori = {
                let k = ui.get_f_kategori().trim().to_string();
                if k.is_empty() { "Barang".to_string() } else { k }
            };
            let stok = ui.get_f_stok().trim().parse::<i32>().unwrap_or(0).max(0);
            let modal_raw = parse_rp(ui.get_f_modal().as_str());
            let harga_modal = unit_modal(modal_raw, stok, ui.get_f_modal_is_total());
            let harga_jual = parse_rp(ui.get_f_jual().as_str());
            let deskripsi = ui.get_f_deskripsi().trim().to_string();
            let link_beli = ui.get_f_link_beli().trim().to_string();
            let now = now_wib();

            let current_edit = editing_id.borrow().clone();
            let mut st = store.borrow_mut();

            let target_id = if let Some(ref eid) = current_edit {
                eid.clone()
            } else {
                let mut n = st.products.len() + 1;
                while st.products.iter().any(|p| p.id == format!("item-{n}")) {
                    n += 1;
                }
                format!("item-{n}")
            };

            let mut fotos = Vec::new();
            for (idx, p) in pending.borrow_mut().drain(..).enumerate() {
                match save_pending_photo(p, &target_id, idx) {
                    Ok(rel) => fotos.push(rel),
                    Err(e) => ui.set_status(e.into()),
                }
            }
            let foto = fotos.first().cloned().unwrap_or_default();

            let msg = if let Some(eid) = current_edit {
                if let Some(item) = st.products.iter_mut().find(|p| p.id == eid) {
                    item.nama = nama;
                    item.kategori = kategori;
                    item.stok = stok;
                    item.harga_modal = harga_modal;
                    item.harga_jual = harga_jual;
                    item.deskripsi = deskripsi;
                    item.link_beli = link_beli;
                    item.foto = foto;
                    item.fotos = fotos;
                    if item.created_at.is_empty() {
                        item.created_at = now.clone();
                    }
                    item.updated_at = now;
                }
                "Perubahan item disimpan."
            } else {
                st.products.push(Product {
                    id: target_id,
                    nama,
                    kategori,
                    stok,
                    harga_modal,
                    harga_jual,
                    deskripsi,
                    link_beli,
                    foto,
                    fotos,
                    created_at: now.clone(),
                    updated_at: now,
                });
                "Item berhasil disimpan."
            };

            match save_store(&path, &st) {
                Ok(()) => {
                    let q = ui.get_query();
                    refresh_ui(&ui, &st, q.as_str());
                    reset_form(&ui, &editing_id, &pending);
                    ui.set_status(msg.into());
                }
                Err(e) => ui.set_status(e.into()),
            }
        });
    }

    // Popup Catat Terjual (input jumlah)
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let selling_id = selling_id.clone();
        ui.on_open_sell(move |id| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(p) = st.products.iter().find(|p| p.id == id.as_str()) {
                *selling_id.borrow_mut() = Some(p.id.clone());
                ui.set_sell_title(p.nama.clone().into());
                ui.set_sell_max_stok(p.stok);
                ui.set_sell_qty("1".into());
                ui.set_sell_open(true);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let selling_id = selling_id.clone();
        ui.on_confirm_sell(move || {
            let Some(ui) = ui_w.upgrade() else { return; };
            let Some(id) = selling_id.borrow().clone() else { return; };
            let qty = parse_rp(ui.get_sell_qty().as_str());
            let mut st = store.borrow_mut();
            match sell_qty_item(&mut st, &id, qty) {
                Ok(n) => {
                    match save_store(&path, &st) {
                        Ok(()) => ui.set_status(format!("Terjual {n} unit.").into()),
                        Err(e) => ui.set_status(e.into()),
                    }
                    *selling_id.borrow_mut() = None;
                    ui.set_sell_open(false);
                    let q = ui.get_query();
                    refresh_ui(&ui, &st, q.as_str());
                }
                Err(e) => ui.set_status(e.into()),
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let selling_id = selling_id.clone();
        ui.on_close_sell(move || {
            *selling_id.borrow_mut() = None;
            if let Some(ui) = ui_w.upgrade() {
                ui.set_sell_open(false);
            }
        });
    }

    // Preview gambar besar
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let preview_state = preview_state.clone();
        ui.on_open_preview(move |id, idx| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let st = store.borrow();
            if let Some(p) = st.products.iter().find(|p| p.id == id.as_str()) {
                let paths = p.all_fotos();
                if !paths.is_empty() {
                    let i = (idx.max(0) as usize).min(paths.len() - 1);
                    *preview_state.borrow_mut() = (p.nama.clone(), paths.clone(), i);
                    update_preview(&ui, &p.nama, &paths, i);
                }
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let preview_state = preview_state.clone();
        ui.on_nav_preview(move |delta| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut ps = preview_state.borrow_mut();
            let len = ps.1.len();
            if len > 1 {
                let next = (ps.2 as isize + delta as isize).rem_euclid(len as isize) as usize;
                ps.2 = next;
                update_preview(&ui, &ps.0, &ps.1, next);
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        ui.on_close_preview(move || {
            if let Some(ui) = ui_w.upgrade() {
                ui.set_preview_open(false);
            }
        });
    }

    ui.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sell_qty_updates_stock_profit_and_timestamp() {
        let mut st = Store {
            products: vec![Product {
                id: "1".into(),
                nama: "Baterai".into(),
                kategori: "Barang".into(),
                stok: 5,
                harga_modal: 2000,
                harga_jual: 3000,
                deskripsi: "".into(),
                link_beli: "".into(),
                foto: "".into(),
                fotos: vec![],
                created_at: "".into(),
                updated_at: "".into(),
            }],
            total_untung_terjual: 0,
        };
        assert_eq!(sell_qty_item(&mut st, "1", 3).unwrap(), 3);
        assert_eq!(st.products[0].stok, 2);
        assert_eq!(st.total_untung_terjual, 3000);
        assert!(!st.products[0].updated_at.is_empty());
        assert!(sell_qty_item(&mut st, "1", 5).is_err());
    }
}
