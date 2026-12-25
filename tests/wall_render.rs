#![cfg(feature = "desktop")]

use pokebrute::wall::{
    HD_1080P, MAX_WALL_SURFACE, TileSlots, UHD_4K, WallBuffer, WallLayout, capped_surface,
};
use slint::{
    ComponentHandle,
    platform::{
        Platform, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
    },
};
use std::{rc::Rc, time::Instant};

slint::slint! {
    #[edition = "1.19"]
    export component WallCanvas inherits Window {
        in property <image> wall-image;
        background: #070b0c;
        Image {
            width: 100%;
            height: 100%;
            source: root.wall-image;
            image-fit: contain;
            image-rendering: pixelated;
        }
    }
}

struct OffscreenPlatform(Rc<MinimalSoftwareWindow>);

impl Platform for OffscreenPlatform {
    fn create_window_adapter(
        &self,
    ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn setup_window(width: u32, height: u32) -> (Rc<MinimalSoftwareWindow>, WallCanvas) {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    slint::platform::set_platform(Box::new(OffscreenPlatform(window.clone()))).unwrap();
    let app = WallCanvas::new().unwrap();
    window
        .window()
        .set_size(slint::PhysicalSize::new(width, height));
    app.show().unwrap();
    (window, app)
}

fn solid_tile(tile_bytes: usize, color: [u8; 4]) -> Vec<u8> {
    color.repeat(tile_bytes / 4)
}

fn tile_color(index: usize, frame: u32) -> [u8; 4] {
    let r = (((index as u32) * 37 + frame * 11) % 256) as u8;
    let g = (((index as u32) * 73 + frame * 17) % 256) as u8;
    let b = (((index as u32) * 131 + frame * 23) % 256) as u8;
    [r, g, b, 255]
}

fn measure_surface(
    window: &Rc<MinimalSoftwareWindow>,
    app: &WallCanvas,
    width: u32,
    height: u32,
    label: &str,
) -> (f64, f64, f64) {
    let layout = WallLayout::for_count(16, 160, 144, 4, 2).unwrap();
    let mut wall = WallBuffer::new(layout, [7, 11, 12, 255], [40, 53, 56, 255]);
    let slots = TileSlots::new(16);
    window
        .window()
        .set_size(slint::PhysicalSize::new(width, height));
    let mut framebuffer = vec![PremultipliedRgbaColor::default(); (width * height) as usize];

    const WARMUP: u32 = 5;
    const SAMPLES: u32 = 60;
    let mut samples_ms = Vec::with_capacity(SAMPLES as usize);

    for frame in 0..(WARMUP + SAMPLES) {
        for index in 0..16 {
            slots.publish(
                index,
                solid_tile(layout.tile_bytes(), tile_color(index, frame)),
                None,
            );
        }
        let started = Instant::now();
        let updated = slots.drain_into(&mut wall);
        assert_eq!(updated, 16);
        app.set_wall_image(wall.to_image());
        window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut framebuffer, width as usize);
        });
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        if frame >= WARMUP {
            samples_ms.push(elapsed_ms);
        }
    }

    samples_ms.sort_by(f64::total_cmp);
    let p50 = samples_ms[samples_ms.len() / 2];
    let p95_index = ((samples_ms.len() as f64) * 0.95).ceil() as usize - 1;
    let p95 = samples_ms[p95_index.min(samples_ms.len() - 1)];
    let max = *samples_ms.last().unwrap();
    println!(
        "{label} ({width}x{height}, 16 changing tiles): p50={p50:.2}ms p95={p95:.2}ms max={max:.2}ms"
    );
    (p50, p95, max)
}

#[test]
fn sixteen_tiles_render_into_one_slint_image_offscreen() {
    let layout = WallLayout::for_count(16, 160, 144, 4, 2).unwrap();
    let (window, app) = setup_window(layout.width, layout.height);
    let mut wall = WallBuffer::new(layout, [7, 11, 12, 255], [40, 53, 56, 255]);
    let slots = TileSlots::new(16);

    for index in 0..16 {
        slots.publish(
            index,
            solid_tile(layout.tile_bytes(), tile_color(index, 1)),
            None,
        );
    }
    assert_eq!(slots.drain_into(&mut wall), 16);
    app.set_wall_image(wall.to_image());
    window.request_redraw();

    let mut framebuffer =
        vec![PremultipliedRgbaColor::default(); (layout.width * layout.height) as usize];
    window.draw_if_needed(|renderer| {
        renderer.render(&mut framebuffer, layout.width as usize);
    });

    for index in 0..16 {
        let (ox, oy) = layout.tile_origin(index).unwrap();
        let cx = ox + layout.tile_width / 2;
        let cy = oy + layout.tile_height / 2;
        let px = framebuffer[(cy * layout.width + cx) as usize];
        let expected = tile_color(index, 1);
        assert_eq!(
            [px.red, px.green, px.blue, px.alpha],
            expected,
            "tile {index} center mismatch"
        );
    }
}

#[test]
#[ignore = "Run in --release to measure 1080p and 4K offscreen frame budgets for #153"]
fn measure_sixteen_tiles_1080p_and_4k_budgets() {
    let (window, app) = setup_window(HD_1080P.0, HD_1080P.1);
    let (_, p95_1080, _) = measure_surface(&window, &app, HD_1080P.0, HD_1080P.1, "1080p");
    assert!(
        p95_1080 < 8.0,
        "1080p p95 {p95_1080:.2}ms exceeded 8.0ms budget"
    );

    let (_, p95_4k, _) = measure_surface(&window, &app, UHD_4K.0, UHD_4K.1, "4K");
    if MAX_WALL_SURFACE == UHD_4K {
        assert!(p95_4k < 16.0, "4K p95 {p95_4k:.2}ms exceeded 16.0ms budget");
    } else {
        assert_eq!(capped_surface(UHD_4K.0, UHD_4K.1), HD_1080P);
    }
}
