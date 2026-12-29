//! HERDR: blurred backdrops, drawn by the headless renderer.
#![cfg(target_os = "linux")]

use gpui::{BorderStyle, Bounds, ContentMask, Corners, DevicePixels, Edges, Hsla, PlatformHeadlessRenderer as _, Point, Quad, Scene, Size};
use gpui_wgpu::WgpuHeadlessRenderer;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

macro_rules! assert_pixel {
    ($image:expr, $x:expr, $y:expr, $expected:expr) => {
        let actual = $image.get_pixel($x, $y).0;
        assert!(actual.iter().zip($expected).all(|(a, b)| a.abs_diff(b) <= 6), "pixel ({}, {}) was {actual:?}, expected {:?}", $x, $y, $expected);
    };
}

fn solid_quad(x: f32, y: f32, width: f32, height: f32, color: Hsla) -> Quad {
    let bounds = Bounds {
        origin: Point {
            x: x.into(),
            y: y.into(),
        },
        size: Size {
            width: width.into(),
            height: height.into(),
        },
    };
    Quad {
        order: 0,
        border_style: BorderStyle::Solid,
        bounds,
        content_mask: ContentMask { bounds },
        background: color.into(),
        border_color: color,
        corner_radii: Corners::default(),
        border_widths: Edges::default(),
    }
}

fn backdrop(x: f32, y: f32, width: f32, height: f32, radius: f32, round: f32) -> gpui::Shadow {
    let bounds = solid_quad(x, y, width, height, gpui::black()).bounds;
    gpui::Shadow {
        order: 0,
        blur_radius: radius.into(),
        bounds,
        corner_radii: Corners::default(),
        content_mask: ContentMask { bounds },
        color: gpui::black(),
        shape_bounds: bounds,
        shape_corner_radii: Corners::all(round.into()),
        inset: false.into(),
        backdrop: true.into(),
    }
}

/// What is under it is blurred; what is outside its rounded shape, or painted later, is not.
#[test]
fn a_backdrop_blurs_only_what_is_under_it() -> anyhow::Result<()> {
    let mut renderer = WgpuHeadlessRenderer::new()?;
    let mut scene = Scene::default();
    scene.insert_primitive(solid_quad(0.0, 0.0, 64.0, 128.0, gpui::red()));
    scene.insert_primitive(solid_quad(64.0, 0.0, 64.0, 128.0, gpui::blue()));
    scene.insert_primitive(backdrop(32.0, 32.0, 64.0, 64.0, 8.0, 20.0));
    scene.insert_primitive(solid_quad(60.0, 60.0, 8.0, 8.0, gpui::white()));
    scene.insert_primitive(backdrop(32.0, 100.0, 64.0, 20.0, 3.0, 0.0));
    scene.finish();

    for _ in 0..2 {
        let image = renderer.render_scene_to_image(&scene, Size { width: DevicePixels(128), height: DevicePixels(128) })?;
        // Untouched: around it, right up to the line, and in the corner it leaves out.
        assert_pixel!(image, 63, 16, RED);
        assert_pixel!(image, 64, 16, BLUE);
        assert_pixel!(image, 34, 34, RED);
        assert_pixel!(image, 93, 93, BLUE);
        // Later than it, and opaque: sharp, and not in the blur.
        assert_pixel!(image, 64, 64, [255, 255, 255, 255]);
        assert_eq!(image.get_pixel(64, 54).0[1], 0);
        // Half and half in the middle, one sigma away, and unchanged far from the line.
        assert_pixel!(image, 63, 44, [131, 0, 124, 255]);
        assert_pixel!(image, 72, 44, [38, 0, 217, 255]);
        assert_pixel!(image, 36, 64, RED);
        assert_pixel!(image, 63, 110, [138, 0, 117, 255]);
    }
    Ok(())
}
