use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel, Weak};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

slint::include_modules!();

const ROWS: usize = 10_000;
const THUMB_CACHE_CAP: usize = 400;

fn make_thumb(index: usize) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(48, 48);
    let px = buf.make_mut_slice();
    let seed = (index as u32).wrapping_mul(2654435761);
    for (i, p) in px.iter_mut().enumerate() {
        let x = (i % 48) as u32;
        let y = (i / 48) as u32;
        *p = Rgba8Pixel {
            r: ((seed >> 16) as u8).wrapping_add(x as u8 * 4),
            g: ((seed >> 8) as u8).wrapping_add(y as u8 * 4),
            b: seed as u8,
            a: 255,
        };
    }
    buf
}

fn main() {
    let t0 = Instant::now();
    let selftest = std::env::args().any(|a| a == "--selftest");
    let ui = MainWindow::new().unwrap();

    let rows: Vec<Row> = (0..ROWS)
        .map(|i| Row {
            name: SharedString::from(format!("IMG_{i:05}.jpg")),
            size: SharedString::from(format!("{} KB", 100 + (i * 37) % 9000)),
            thumb: Image::default(),
            loaded: false,
        })
        .collect();
    let model = Rc::new(VecModel::from(rows));
    ui.set_rows(ModelRc::from(model.clone()));
    ui.set_status("Idle".into());

    // Bounded thumbnail workers: 2 threads, bounded queue.
    let (tx, rx) = mpsc::sync_channel::<usize>(256);
    let rx = Arc::new(Mutex::new(rx));
    let loaded_order: Rc<std::cell::RefCell<VecDeque<usize>>> = Default::default();
    for _ in 0..2 {
        let rx = rx.clone();
        let weak: Weak<MainWindow> = ui.as_weak();
        std::thread::spawn(move || loop {
            let idx = match rx.lock().unwrap().recv() {
                Ok(i) => i,
                Err(_) => break,
            };
            let buf = make_thumb(idx);
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    let m = ui.get_rows();
                    if let Some(vm) = m.as_any().downcast_ref::<VecModel<Row>>() {
                        if let Some(mut r) = vm.row_data(idx) {
                            r.thumb = Image::from_rgba8(buf);
                            r.loaded = true;
                            vm.set_row_data(idx, r);
                        }
                    }
                }
            });
        });
    }
    {
        let tx = tx.clone();
        let model = model.clone();
        let order = loaded_order.clone();
        ui.on_need_thumb(move |i| {
            let i = i as usize;
            if tx.try_send(i).is_ok() {
                let mut o = order.borrow_mut();
                o.push_back(i);
                while o.len() > THUMB_CACHE_CAP {
                    if let Some(old) = o.pop_front() {
                        if let Some(mut r) = model.row_data(old) {
                            r.thumb = Image::default();
                            r.loaded = false;
                            model.set_row_data(old, r);
                        }
                    }
                }
            }
        });
    }

    // Cancellable background work.
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_clicked: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    {
        let cancel = cancel.clone();
        let clicked = cancel_clicked.clone();
        let weak = ui.as_weak();
        ui.on_start(move || {
            cancel.store(false, Ordering::SeqCst);
            *clicked.lock().unwrap() = None;
            let cancel = cancel.clone();
            let clicked = clicked.clone();
            let weak = weak.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_status("Working...".into());
            }
            std::thread::spawn(move || {
                let mut h: u64 = 1469598103934665603;
                let total = 4_000_000_000u64;
                let mut last = Instant::now();
                let mut i = 0u64;
                while i < total {
                    for _ in 0..1_000_000 {
                        h = (h ^ i).wrapping_mul(1099511628211);
                        i += 1;
                    }
                    if cancel.load(Ordering::Relaxed) {
                        let lat = clicked.lock().unwrap().map(|t| t.elapsed());
                        println!("WORKER_STOP_LATENCY_MS={:?}", lat.map(|d| d.as_secs_f64() * 1000.0));
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_status("Cancelled".into());
                            }
                        });
                        return;
                    }
                    if last.elapsed() > Duration::from_millis(100) {
                        last = Instant::now();
                        let p = i as f32 / total as f32;
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_progress(p);
                            }
                        });
                    }
                }
                println!("done {h}");
            });
        });
    }
    {
        let cancel = cancel.clone();
        let clicked = cancel_clicked.clone();
        let weak = ui.as_weak();
        ui.on_cancel(move || {
            let t = Instant::now();
            *clicked.lock().unwrap() = Some(t);
            cancel.store(true, Ordering::SeqCst);
            if let Some(ui) = weak.upgrade() {
                ui.set_status("Cancelling...".into());
            }
            println!("UI_ACK_LATENCY_MS={:.3}", t.elapsed().as_secs_f64() * 1000.0);
        });
    }

    if selftest {
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(3000), move || {
            if let Some(ui) = weak.upgrade() {
                ui.invoke_start();
            }
        });
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(5000), move || {
            if let Some(ui) = weak.upgrade() {
                ui.invoke_cancel();
            }
        });
    }

    ui.show().unwrap();
    println!("STARTUP_TO_SHOW_MS={:.1}", t0.elapsed().as_secs_f64() * 1000.0);
    slint::run_event_loop().unwrap();
}
