use serde::{Deserialize, Serialize};
use slint::{ModelRc, VecModel};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

slint::include_modules!();

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Product {
    id: String,
    nama: String,
    kategori: String,
    stok: i32,
    harga_modal: i32,
    harga_jual: i32,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Store {
    products: Vec<Product>,
    total_untung_terjual: i32,
}

fn store_path() -> PathBuf {
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("data").join("stokniaga.json")
}

fn load_store(path: &PathBuf) -> Store {
    let Ok(raw) = fs::read_to_string(path) else {
        return Store::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_store(path: &PathBuf, store: &Store) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Gagal buat folder data: {e}"))?;
    }
    let json = serde_json::to_string_pretty(store).map_err(|e| format!("Gagal serialize: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Gagal simpan file: {e}"))
}

fn refresh_ui(ui: &AppWindow, store: &Store, query: &str) {
    let q = query.trim().to_lowercase();
    let rows: Vec<ItemRow> = store
        .products
        .iter()
        .filter(|p| {
            q.is_empty()
                || p.nama.to_lowercase().contains(&q)
                || p.kategori.to_lowercase().contains(&q)
        })
        .map(|p| ItemRow {
            id: p.id.clone().into(),
            nama: p.nama.clone().into(),
            kategori: p.kategori.clone().into(),
            stok: p.stok,
            harga_jual: p.harga_jual,
            untung: p.harga_jual - p.harga_modal,
        })
        .collect();

    let total_stok: i32 = store.products.iter().map(|p| p.stok).sum();
    ui.set_items(ModelRc::from(Rc::new(VecModel::from(rows))));
    ui.set_total_item(store.products.len() as i32);
    ui.set_total_stok(total_stok);
    ui.set_total_untung(store.total_untung_terjual);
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

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let path = store_path();
    let store = Rc::new(RefCell::new(load_store(&path)));

    refresh_ui(&ui, &store.borrow(), "");
    ui.set_status(format!("Data: {}", path.display()).into());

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
            let harga_modal = ui.get_f_modal().trim().parse::<i32>().unwrap_or(0).max(0);
            let harga_jual = ui.get_f_jual().trim().parse::<i32>().unwrap_or(0).max(0);

            let mut st = store.borrow_mut();
            let id = format!("item-{}", st.products.len() + 1);
            st.products.push(Product { id, nama, kategori, stok, harga_modal, harga_jual });
            match save_store(&path, &st) {
                Ok(()) => {
                    ui.set_f_nama("".into());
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

    ui.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sell_updates_stock_and_profit() {
        let mut st = Store {
            products: vec![Product {
                id: "1".into(),
                nama: "Pulsa 10k".into(),
                kategori: "Pulsa".into(),
                stok: 2,
                harga_modal: 10000,
                harga_jual: 12000,
            }],
            total_untung_terjual: 0,
        };
        assert!(sell_one_item(&mut st, "1"));
        assert_eq!(st.products[0].stok, 1);
        assert_eq!(st.total_untung_terjual, 2000);
    }
}
