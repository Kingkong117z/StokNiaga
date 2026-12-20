#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use slint::{Image, ModelRc, VecModel};
use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;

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
    File(PathBuf),
    Raw { bytes: Vec<u8>, ext: String },
    Rgba { width: u32, height: u32, bytes: Vec<u8> },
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
    match photo {
        PendingPhoto::File(src) => {
            let ext = src
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("png")
                .to_lowercase();
            let rel = format!("images/{id}-{idx}.{ext}");
            fs::copy(&src, app_dir().join(&rel)).map_err(|e| format!("Gagal salin foto: {e}"))?;
            Ok(rel)
        }
        PendingPhoto::Raw { bytes, ext } => {
            let rel = format!("images/{id}-{idx}.{ext}");
            fs::write(app_dir().join(&rel), bytes).map_err(|e| format!("Gagal simpan foto URL: {e}"))?;
            Ok(rel)
        }
        PendingPhoto::Rgba { width, height, bytes } => {
            let img = image::RgbaImage::from_raw(width, height, bytes)
                .ok_or_else(|| "Data gambar clipboard tidak valid.".to_string())?;
            let rel = format!("images/{id}-{idx}.png");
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

fn refresh_ui(ui: &AppWindow, store: &Store, query: &str) {
    let base = app_dir();
    let q = query.trim().to_lowercase();
    let rows: Vec<ItemRow> = store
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
            ItemRow {
                id: p.id.clone().into(),
                nama: p.nama.clone().into(),
                kategori: p.kategori.clone().into(),
                stok: p.stok,
                harga_jual_fmt: fmt_rp(p.harga_jual).into(),
                untung_fmt: fmt_rp(untung).into(),
                untung_negatif: untung < 0,
                deskripsi: p.deskripsi.clone().into(),
                link_beli: p.link_beli.clone().into(),
                foto_count: loaded.len() as i32,
                foto1: loaded.first().cloned().unwrap_or_default(),
                foto2: loaded.get(1).cloned().unwrap_or_default(),
                foto3: loaded.get(2).cloned().unwrap_or_default(),
            }
        })
        .collect();

    let total_stok: i32 = store.products.iter().map(|p| p.stok).sum();
    ui.set_items(ModelRc::from(Rc::new(VecModel::from(rows))));
    ui.set_total_item(fmt_rp(store.products.len() as i32).into());
    ui.set_total_stok(fmt_rp(total_stok).into());
    ui.set_total_untung_fmt(fmt_rp(store.total_untung_terjual).into());
}

fn sell_one_item(store: &mut Store, id: &str) -> bool {
    if let Some(p) = store.products.iter_mut().find(|p| p.id == id) {
        if p.stok > 0 {
            p.stok -= 1;
            store.total_untung_terjual += p.harga_jual - p.harga_modal;
            return true;
        }
    }
    false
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

    // Tambah item
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        let pending = pending.clone();
        ui.on_add_item(move || {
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

            let mut st = store.borrow_mut();
            let id = format!("item-{}", st.products.len() + 1);
            let mut fotos = Vec::new();
            for (idx, p) in pending.borrow_mut().drain(..).enumerate() {
                match save_pending_photo(p, &id, idx) {
                    Ok(rel) => fotos.push(rel),
                    Err(e) => ui.set_status(e.into()),
                }
            }
            let foto = fotos.first().cloned().unwrap_or_default();

            st.products.push(Product {
                id,
                nama,
                kategori,
                stok,
                harga_modal,
                harga_jual,
                deskripsi,
                link_beli,
                foto,
                fotos,
            });
            match save_store(&path, &st) {
                Ok(()) => {
                    ui.set_f_nama("".into());
                    ui.set_f_deskripsi("".into());
                    ui.set_f_link_beli("".into());
                    ui.set_f_foto_label(format!("0/{MAX_PHOTOS} foto").into());
                    ui.set_status("Item berhasil disimpan.".into());
                    let q = ui.get_query();
                    refresh_ui(&ui, &st, q.as_str());
                }
                Err(e) => ui.set_status(e.into()),
            }
        });
    }

    // Jual 1 unit
    {
        let ui_w = ui.as_weak();
        let store = store.clone();
        let path = path.clone();
        ui.on_sell_one(move |id| {
            let Some(ui) = ui_w.upgrade() else { return; };
            let mut st = store.borrow_mut();
            if sell_one_item(&mut st, id.as_str()) {
                match save_store(&path, &st) {
                    Ok(()) => ui.set_status("Terjual 1 unit.".into()),
                    Err(e) => ui.set_status(e.into()),
                }
                let q = ui.get_query();
                refresh_ui(&ui, &st, q.as_str());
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
    fn format_parse_and_legacy_json() {
        assert_eq!(fmt_rp(2000), "2.000");
        assert_eq!(parse_rp("10.000"), 10000);
        assert_eq!(unit_modal(10000, 5, true), 2000);
        let legacy = r#"{"id":"1","nama":"Lama","kategori":"Barang","stok":1,"harga_modal":1000,"harga_jual":2000}"#;
        let p: Product = serde_json::from_str(legacy).unwrap();
        assert_eq!(p.deskripsi, "");
        assert_eq!(p.link_beli, "");
    }
}
