//! OpenGL ES 3.0 sky dome, sun, moon, starfield and drifting Minecraft cloud deck.

use anyhow::{Context as _, Result};
use assets::weather_textures::{WeatherImage, WeatherTextures, decode_weather_textures};
use assets::{AtmosphereRole, RuntimeAtmosphereAssets, carriers};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use glow::HasContext as _;
use render_model::celestial;
use std::f32::consts::TAU;
use std::path::Path;

const SKY_VERT: &str = r#"#version 300 es
precision highp float;

const vec2 POS[3] = vec2[3](vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));

uniform mat4 u_inv_view_proj;

out vec3 v_dir;

void main() {
    vec2 ndc = POS[gl_VertexID];
    gl_Position = vec4(ndc, 0.9999, 1.0);
    vec4 world = u_inv_view_proj * vec4(ndc, 1.0, 1.0);
    v_dir = world.xyz / max(abs(world.w), 0.0001);
}
"#;

const SKY_FRAG: &str = r#"#version 300 es
precision highp float;

uniform vec3 u_zenith;
uniform vec3 u_horizon;
uniform vec3 u_sun_dir;
uniform vec4 u_sunrise;
uniform float u_star_alpha;
uniform float u_end;
uniform sampler2D u_end_sky;

in vec3 v_dir;
out vec4 o_color;

// The cube around the End repeats its picture sixteen times on each face.
vec2 end_sky_uv(vec3 ray) {
    vec3 size = abs(ray);
    vec3 face = ray.xyz;
    if (size.x >= size.y && size.x >= size.z) {
        face = ray.yzx;
    } else if (size.y >= size.z) {
        face = ray.xzy;
    }
    return (face.xy / abs(face.z) * 0.5 + 0.5) * 16.0;
}

float hash31(vec3 p) {
    p = fract(p * 0.1031);
    p += dot(p, p.yzx + 33.33);
    return fract((p.x + p.y) * p.z);
}

void main() {
    vec3 dir = normalize(v_dir);
    if (u_end > 0.5) {
        o_color = vec4(texture(u_end_sky, end_sky_uv(dir)).rgb * 2.0 * u_horizon, 1.0);
        return;
    }
    // Below the horizon the sky has the color of fog, so that the end of the world doesn't show.
    float up = clamp(dir.y, 0.0, 1.0);
    vec3 col = mix(u_horizon, u_zenith, pow(up, 0.55));
    if (u_sunrise.a > 0.001) {
        float sun_dot = max(dot(normalize(vec3(dir.x, max(dir.y, 0.0), dir.z)), normalize(vec3(u_sun_dir.x, 0.0, u_sun_dir.z))), 0.0);
        float band = pow(sun_dot, 3.0) * pow(1.0 - up, 2.2) * u_sunrise.a;
        col = mix(col, u_sunrise.rgb, clamp(band, 0.0, 1.0));
    }
    if (u_star_alpha > 0.01 && dir.y > 0.04) {
        vec3 cell = floor(dir * 96.0);
        float rnd = hash31(cell);
        if (rnd > 0.994) {
            vec3 frac = fract(dir * 96.0) - 0.5;
            float star = smoothstep(0.32, 0.08, length(frac));
            col += vec3(0.95, 0.97, 1.0) * star * u_star_alpha * smoothstep(0.04, 0.25, dir.y);
        }
    }
    o_color = vec4(col, 1.0);
}
"#;

const QUAD_VERT: &str = r#"#version 300 es
precision highp float;

uniform mat4 u_view_proj;
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;

out vec2 v_uv;
out vec4 v_color;
out float v_dist;

void main() {
    gl_Position = u_view_proj * vec4(a_pos, 1.0);
    // Clouds reach farther than the blocks that the projection is made for.
    gl_Position.z = 0.0;
    v_uv = a_uv;
    v_color = a_color;
    v_dist = length(a_pos.xz);
}
"#;

const QUAD_FRAG: &str = r#"#version 300 es
precision highp float;

uniform sampler2D u_tex;
uniform float u_use_tex;
uniform float u_fog_start;
uniform float u_fog_end;
uniform vec3 u_fog_color;

in vec2 v_uv;
in vec4 v_color;
in float v_dist;
out vec4 o_color;

void main() {
    vec4 tex = u_use_tex > 0.5 ? texture(u_tex, v_uv) : vec4(1.0);
    vec4 c = tex * v_color;
    if (c.a < 0.02) {
        discard;
    }
    float fog = clamp((v_dist - u_fog_start) / max(u_fog_end - u_fog_start, 1.0), 0.0, 1.0);
    o_color = vec4(mix(c.rgb, u_fog_color, fog), c.a * (1.0 - fog * 0.85));
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SkyQuadVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

/// What the game's files tell about skies. The renderer has stand-ins for what is missing.
#[derive(Default)]
pub struct SkyArtwork {
    /// The sun, the moon, the clouds and the colors of fog.
    pub atmosphere: Option<RuntimeAtmosphereAssets>,
    /// Drops, flakes and the End's sky.
    pub weather: Option<WeatherTextures>,
}

impl SkyArtwork {
    pub fn load(assets_dir: Option<&Path>) -> Self {
        let Some(dir) = assets_dir else {
            return Self::default();
        };
        let read = |file: &str| {
            let path = dir.join(file);
            std::fs::read(&path).with_context(|| format!("read {}", path.display()))
        };
        let atmosphere = read(carriers::ATMOSPHERE.output)
            .and_then(|bytes| Ok(RuntimeAtmosphereAssets::decode(&bytes)?));
        let weather =
            read(carriers::WEATHER.output).and_then(|bytes| Ok(decode_weather_textures(&bytes)?.0));
        Self {
            atmosphere: atmosphere
                .inspect_err(|error| eprintln!("plain sun, moon, clouds and fog: {error:#}"))
                .ok(),
            weather: weather
                .inspect_err(|error| eprintln!("plain rain, snow and sky in the End: {error:#}"))
                .ok(),
        }
    }
}

/// How the weather changes the look of the Overworld, each part from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Storm {
    /// How hard it rains or snows.
    pub rain: f32,
    pub thunder: f32,
    /// How much the rain clouds the view. It comes and goes later than the rain.
    pub haze: f32,
    /// How bright the last bolt of lightning still is.
    pub flash: f32,
}

/// What a frame shows behind everything else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    pub sky: Sky,
    /// The color of the sky overhead.
    pub zenith: [f32; 3],
    /// The color of fog and of an open sky at the horizon.
    pub horizon: [f32; 3],
    /// The distances at which fog starts and hides everything.
    pub fog_range: [f32; 2],
    /// Hides the sun, the moon and the stars of an open sky, and darkens its clouds.
    pub storm: Storm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sky {
    /// With the sun, the moon, stars and clouds.
    Open,
    /// Nothing but fog.
    Fog,
    /// The End's.
    End,
}

impl Backdrop {
    /// The Overworld's clear sky at a time of day over a world that ends after `view_blocks`.
    pub fn open(world_time_ticks: i64, view_blocks: f32) -> Self {
        let angle = celestial::celestial_angle(world_time_ticks as f64);
        let day = celestial::day_plateau(angle);
        let base_sky = celestial::sky_colour_for_temperature(0.8);
        let zenith = [
            (base_sky[0] * (0.04 + 0.96 * day)).clamp(0.01, 1.0),
            (base_sky[1] * (0.05 + 0.95 * day)).clamp(0.01, 1.0),
            (base_sky[2] * (0.09 + 0.91 * day)).clamp(0.03, 1.0),
        ];
        let horizon = [
            (0.03 + 0.72 * day).clamp(0.02, 1.0),
            (0.04 + 0.81 * day).clamp(0.02, 1.0),
            (0.08 + 0.90 * day).clamp(0.05, 1.0),
        ];
        Self {
            sky: Sky::Open,
            zenith,
            horizon,
            fog_range: [view_blocks * 0.62, view_blocks],
            storm: Storm::default(),
        }
    }
}

const SKY_RING_SLOTS: usize = 3;
const INITIAL_SKY_VBO_BYTES: usize = 64 * 1024;

/// GLES 3.0 sky, sun, moon, stars, and drifting cloud renderer.
pub struct SkyRenderer {
    sky_program: glow::Program,
    sky_vao: glow::VertexArray,
    u_inv_vp: glow::UniformLocation,
    u_zenith: glow::UniformLocation,
    u_horizon: glow::UniformLocation,
    u_sun_dir: glow::UniformLocation,
    u_sunrise: glow::UniformLocation,
    u_star_alpha: glow::UniformLocation,
    u_end: glow::UniformLocation,
    /// The End shows plain fog without it.
    end_sky_tex: Option<glow::Texture>,

    quad_program: glow::Program,
    quad_vaos: [glow::VertexArray; SKY_RING_SLOTS],
    quad_vbos: [glow::Buffer; SKY_RING_SLOTS],
    quad_caps: [usize; SKY_RING_SLOTS],
    ring_idx: usize,
    u_quad_vp: glow::UniformLocation,
    u_quad_use_tex: glow::UniformLocation,
    u_quad_fog_start: glow::UniformLocation,
    u_quad_fog_end: glow::UniformLocation,
    u_quad_fog_color: glow::UniformLocation,

    sun_tex: glow::Texture,
    moon_tex: glow::Texture,
    cloud_cells: Vec<[i32; 2]>,
    scratch: Vec<SkyQuadVertex>,
}

impl SkyRenderer {
    pub fn new(gl: &glow::Context, artwork: &SkyArtwork) -> Result<Self, String> {
        let atmosphere = artwork.atmosphere.as_ref();
        let end_sky = artwork.weather.as_ref().map(|weather| &weather.end_sky);
        // SAFETY: current GLES 3.0 context on the owning main thread.
        unsafe {
            let sky_program = link_program(gl, SKY_VERT, SKY_FRAG)?;
            let sky_vao = gl.create_vertex_array()?;
            let u_inv_vp = gl
                .get_uniform_location(sky_program, "u_inv_view_proj")
                .ok_or("missing u_inv_view_proj")?;
            let u_zenith = gl
                .get_uniform_location(sky_program, "u_zenith")
                .ok_or("missing u_zenith")?;
            let u_horizon = gl
                .get_uniform_location(sky_program, "u_horizon")
                .ok_or("missing u_horizon")?;
            let u_sun_dir = gl
                .get_uniform_location(sky_program, "u_sun_dir")
                .ok_or("missing u_sun_dir")?;
            let u_sunrise = gl
                .get_uniform_location(sky_program, "u_sunrise")
                .ok_or("missing u_sunrise")?;
            let u_star_alpha = gl
                .get_uniform_location(sky_program, "u_star_alpha")
                .ok_or("missing u_star_alpha")?;
            let u_end = gl
                .get_uniform_location(sky_program, "u_end")
                .ok_or("missing u_end")?;

            let quad_program = link_program(gl, QUAD_VERT, QUAD_FRAG)?;
            gl.use_program(Some(quad_program));
            gl.uniform_1_i32(gl.get_uniform_location(quad_program, "u_tex").as_ref(), 0);
            let u_quad_vp = gl
                .get_uniform_location(quad_program, "u_view_proj")
                .ok_or("missing u_view_proj")?;
            let u_quad_use_tex = gl
                .get_uniform_location(quad_program, "u_use_tex")
                .ok_or("missing u_use_tex")?;
            let u_quad_fog_start = gl
                .get_uniform_location(quad_program, "u_fog_start")
                .ok_or("missing u_fog_start")?;
            let u_quad_fog_end = gl
                .get_uniform_location(quad_program, "u_fog_end")
                .ok_or("missing u_fog_end")?;
            let u_quad_fog_color = gl
                .get_uniform_location(quad_program, "u_fog_color")
                .ok_or("missing u_fog_color")?;

            let stride = size_of::<SkyQuadVertex>() as i32;
            let mut quad_vaos_vec = Vec::with_capacity(SKY_RING_SLOTS);
            let mut quad_vbos_vec = Vec::with_capacity(SKY_RING_SLOTS);
            for _ in 0..SKY_RING_SLOTS {
                let vao = gl.create_vertex_array()?;
                let vbo = gl.create_buffer()?;
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_size(
                    glow::ARRAY_BUFFER,
                    INITIAL_SKY_VBO_BYTES as i32,
                    glow::DYNAMIC_DRAW,
                );
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 12);
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, stride, 20);
                quad_vaos_vec.push(vao);
                quad_vbos_vec.push(vbo);
            }
            let quad_vaos: [glow::VertexArray; SKY_RING_SLOTS] =
                quad_vaos_vec.try_into().expect("fixed ring size");
            let quad_vbos: [glow::Buffer; SKY_RING_SLOTS] =
                quad_vbos_vec.try_into().expect("fixed ring size");

            let end_sky_tex = end_sky.map(|image| upload_tile(gl, image)).transpose()?;
            let sun_tex = upload_sun_texture(gl, atmosphere)?;
            let moon_tex = upload_moon_texture(gl, atmosphere)?;
            let cloud_cells = build_cloud_pattern(atmosphere);

            Ok(Self {
                sky_program,
                sky_vao,
                u_inv_vp,
                u_zenith,
                u_horizon,
                u_sun_dir,
                u_sunrise,
                u_star_alpha,
                u_end,
                end_sky_tex,
                quad_program,
                quad_vaos,
                quad_vbos,
                quad_caps: [INITIAL_SKY_VBO_BYTES; SKY_RING_SLOTS],
                ring_idx: 0,
                u_quad_vp,
                u_quad_use_tex,
                u_quad_fog_start,
                u_quad_fog_end,
                u_quad_fog_color,
                sun_tex,
                moon_tex,
                cloud_cells,
                scratch: Vec::with_capacity(2048),
            })
        }
    }

    /// Draws what lies behind the terrain: `backdrop` and, in an open sky, the sun, the moon,
    /// stars and drifting blocky clouds.
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        view_proj: Mat4,
        camera_pos: Vec3,
        backdrop: &Backdrop,
        world_time_ticks: i64,
        elapsed_seconds: f32,
    ) {
        let &Backdrop {
            sky,
            zenith,
            horizon,
            storm: Storm { rain, thunder, .. },
            ..
        } = backdrop;
        let angle = celestial::celestial_angle(world_time_ticks as f64);
        let sun_dir = Vec3::from_array(celestial::sun_direction(angle)).normalize_or(Vec3::Y);
        let open = sky == Sky::Open;
        let (sunrise, stars) = if open {
            (
                celestial::sunrise_band(angle, rain),
                celestial::star_brightness(angle, rain),
            )
        } else {
            ([0.0; 4], 0.0)
        };
        let end_sky = self.end_sky_tex.filter(|_| sky == Sky::End);
        let inv_vp = view_proj.inverse();

        // SAFETY: all GL handles are live on the current context.
        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);

            // 1. Sky gradient + sunrise band + stars.
            gl.use_program(Some(self.sky_program));
            gl.bind_vertex_array(Some(self.sky_vao));
            gl.uniform_matrix_4_f32_slice(Some(&self.u_inv_vp), false, &inv_vp.to_cols_array());
            gl.uniform_3_f32(Some(&self.u_zenith), zenith[0], zenith[1], zenith[2]);
            gl.uniform_3_f32(Some(&self.u_horizon), horizon[0], horizon[1], horizon[2]);
            gl.uniform_3_f32(Some(&self.u_sun_dir), sun_dir.x, sun_dir.y, sun_dir.z);
            gl.uniform_4_f32(
                Some(&self.u_sunrise),
                sunrise[0],
                sunrise[1],
                sunrise[2],
                sunrise[3],
            );
            gl.uniform_1_f32(Some(&self.u_star_alpha), stars);
            gl.uniform_1_f32(Some(&self.u_end), f32::from(u8::from(end_sky.is_some())));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(end_sky.unwrap_or(self.sun_tex)));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            if open {
                // Build sun, moon, and drifting clouds into one ring-VBO upload per frame.
                self.scratch.clear();
                let shine = (1.0 - 2.0 * rain).max(0.0);
                let sun_first = 0i32;
                push_billboard(
                    &mut self.scratch,
                    sun_dir * 100.0,
                    24.0,
                    [0.0, 0.0, 1.0, 1.0],
                    [1.0, 1.0, 1.0, shine],
                );
                let sun_count = self.scratch.len() as i32 - sun_first;

                let phase = ((world_time_ticks.div_euclid(i64::from(world::TICKS_PER_DAY)) % 8 + 8)
                    % 8) as u32;
                let col = (phase % 4) as f32 * 0.25;
                let row = (phase / 4) as f32 * 0.5;
                let moon_first = self.scratch.len() as i32;
                push_billboard(
                    &mut self.scratch,
                    -sun_dir * 100.0,
                    18.0,
                    [col, row, col + 0.25, row + 0.5],
                    [0.95, 0.96, 1.0, 0.95 * shine],
                );
                let moon_count = self.scratch.len() as i32 - moon_first;

                let cloud_first = self.scratch.len() as i32;
                let day = celestial::day_plateau(angle);
                let cloud_rgb = [0.18 + 0.80 * day, 0.20 + 0.78 * day, 0.25 + 0.74 * day];
                let cloud_rgb = celestial::storm_tint(cloud_rgb, rain, thunder);
                let cloud_y = 128.0 - camera_pos.y;
                if cloud_y.abs() < 160.0 {
                    let cell_size = 12.0f32;
                    let drift = (elapsed_seconds * 0.5).rem_euclid(cell_size * 32.0);
                    let snap_x = ((camera_pos.x + drift) / cell_size).floor() * cell_size;
                    let snap_z = (camera_pos.z / cell_size).floor() * cell_size;
                    let origin_x = snap_x - camera_pos.x - drift;
                    let origin_z = snap_z - camera_pos.z;

                    for &[gx, gz] in &self.cloud_cells {
                        let cx = origin_x + gx as f32 * cell_size;
                        let cz = origin_z + gz as f32 * cell_size;
                        if cx * cx + cz * cz > 210.0 * 210.0 {
                            continue;
                        }
                        let col = [cloud_rgb[0], cloud_rgb[1], cloud_rgb[2], 0.78];
                        push_horizontal_quad(&mut self.scratch, [cx, cloud_y, cz], cell_size, col);
                    }
                }
                let cloud_count = self.scratch.len() as i32 - cloud_first;

                let slot = self.ring_idx;
                self.ring_idx = (self.ring_idx + 1) % SKY_RING_SLOTS;
                let bytes: &[u8] = bytemuck::cast_slice(&self.scratch);
                gl.use_program(Some(self.quad_program));
                gl.bind_vertex_array(Some(self.quad_vaos[slot]));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.quad_vbos[slot]));
                if bytes.len() > self.quad_caps[slot] {
                    let new_cap = bytes.len().next_power_of_two().max(INITIAL_SKY_VBO_BYTES);
                    gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::DYNAMIC_DRAW);
                    self.quad_caps[slot] = new_cap;
                }
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
                gl.uniform_matrix_4_f32_slice(
                    Some(&self.u_quad_vp),
                    false,
                    &view_proj.to_cols_array(),
                );
                gl.uniform_1_f32(Some(&self.u_quad_use_tex), 1.0);
                gl.uniform_1_f32(Some(&self.u_quad_fog_start), 9999.0);
                gl.uniform_1_f32(Some(&self.u_quad_fog_end), 10000.0);
                gl.uniform_3_f32(
                    Some(&self.u_quad_fog_color),
                    horizon[0],
                    horizon[1],
                    horizon[2],
                );
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE);

                // Sun & Moon billboards (additive blend like vanilla Minecraft).
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.sun_tex));
                gl.draw_arrays(glow::TRIANGLES, sun_first, sun_count);

                gl.bind_texture(glow::TEXTURE_2D, Some(self.moon_tex));
                gl.draw_arrays(glow::TRIANGLES, moon_first, moon_count);

                if cloud_count > 0 {
                    gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                    gl.uniform_1_f32(Some(&self.u_quad_use_tex), 0.0);
                    gl.uniform_1_f32(Some(&self.u_quad_fog_start), 90.0);
                    gl.uniform_1_f32(Some(&self.u_quad_fog_end), 200.0);
                    gl.draw_arrays(glow::TRIANGLES, cloud_first, cloud_count);
                }
            }

            gl.disable(glow::BLEND);
            gl.depth_mask(true);
            gl.enable(glow::DEPTH_TEST);
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        // SAFETY: frees owned GL handles once at shutdown.
        unsafe {
            if let Some(texture) = self.end_sky_tex {
                gl.delete_texture(texture);
            }
            gl.delete_texture(self.sun_tex);
            gl.delete_texture(self.moon_tex);
            for vbo in self.quad_vbos {
                gl.delete_buffer(vbo);
            }
            for vao in self.quad_vaos {
                gl.delete_vertex_array(vao);
            }
            gl.delete_vertex_array(self.sky_vao);
            gl.delete_program(self.quad_program);
            gl.delete_program(self.sky_program);
        }
    }
}

fn push_billboard(
    out: &mut Vec<SkyQuadVertex>,
    center: Vec3,
    half_size: f32,
    uv: [f32; 4],
    color: [f32; 4],
) {
    let forward = (-center).normalize_or(Vec3::NEG_Y);
    let up_ref = if forward.z.abs() < 0.9 {
        Vec3::Z
    } else {
        Vec3::X
    };
    let right = forward.cross(up_ref).normalize() * half_size;
    let up = right.cross(forward).normalize() * half_size;
    let p0 = (center - right - up).to_array();
    let p1 = (center + right - up).to_array();
    let p2 = (center + right + up).to_array();
    let p3 = (center - right + up).to_array();
    let v0 = SkyQuadVertex {
        pos: p0,
        uv: [uv[0], uv[3]],
        color,
    };
    let v1 = SkyQuadVertex {
        pos: p1,
        uv: [uv[2], uv[3]],
        color,
    };
    let v2 = SkyQuadVertex {
        pos: p2,
        uv: [uv[2], uv[1]],
        color,
    };
    let v3 = SkyQuadVertex {
        pos: p3,
        uv: [uv[0], uv[1]],
        color,
    };
    out.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);
}

fn push_horizontal_quad(
    out: &mut Vec<SkyQuadVertex>,
    origin: [f32; 3],
    size: f32,
    color: [f32; 4],
) {
    let [x, y, z] = origin;
    let v0 = SkyQuadVertex {
        pos: [x, y, z],
        uv: [0.0, 0.0],
        color,
    };
    let v1 = SkyQuadVertex {
        pos: [x + size, y, z],
        uv: [1.0, 0.0],
        color,
    };
    let v2 = SkyQuadVertex {
        pos: [x + size, y, z + size],
        uv: [1.0, 1.0],
        color,
    };
    let v3 = SkyQuadVertex {
        pos: [x, y, z + size],
        uv: [0.0, 1.0],
        color,
    };
    out.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);
}

pub(super) unsafe fn upload_rgba_texture(
    gl: &glow::Context,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<glow::Texture, String> {
    // SAFETY: valid GLES 3.0 texture upload on active context.
    unsafe {
        let tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::NEAREST as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::NEAREST as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            width as i32,
            height as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(rgba)),
        );
        Ok(tex)
    }
}

/// Uploads a picture that repeats in both directions.
unsafe fn upload_tile(gl: &glow::Context, image: &WeatherImage) -> Result<glow::Texture, String> {
    // SAFETY: forwarded from caller.
    unsafe {
        let texture = upload_rgba_texture(gl, image.width, image.height, &image.rgba8)?;
        for axis in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, axis, glow::REPEAT as i32);
        }
        Ok(texture)
    }
}

unsafe fn upload_sun_texture(
    gl: &glow::Context,
    atmosphere: Option<&RuntimeAtmosphereAssets>,
) -> Result<glow::Texture, String> {
    if let Some(tex) = atmosphere.and_then(|a| a.texture(AtmosphereRole::Sun)) {
        // SAFETY: forwarded from caller.
        return unsafe { upload_rgba_texture(gl, tex.width, tex.height, &tex.rgba8) };
    }
    let mut rgba = vec![0u8; 32 * 32 * 4];
    for y in 0..32usize {
        for x in 0..32usize {
            let inside = (10..22).contains(&x) && (10..22).contains(&y);
            let glow_ring = (7..25).contains(&x) && (7..25).contains(&y);
            let idx = (y * 32 + x) * 4;
            if inside {
                rgba[idx..idx + 4].copy_from_slice(&[255, 248, 200, 255]);
            } else if glow_ring {
                rgba[idx..idx + 4].copy_from_slice(&[255, 210, 110, 96]);
            }
        }
    }
    // SAFETY: forwarded from caller.
    unsafe { upload_rgba_texture(gl, 32, 32, &rgba) }
}

unsafe fn upload_moon_texture(
    gl: &glow::Context,
    atmosphere: Option<&RuntimeAtmosphereAssets>,
) -> Result<glow::Texture, String> {
    if let Some(tex) = atmosphere.and_then(|a| a.texture(AtmosphereRole::MoonPhases)) {
        // SAFETY: forwarded from caller.
        return unsafe { upload_rgba_texture(gl, tex.width, tex.height, &tex.rgba8) };
    }
    // Fallback 4x2 moon phase sheet (64x32) with full moon in all phases.
    let mut rgba = vec![0u8; 64 * 32 * 4];
    for py in 0..2usize {
        for px in 0..4usize {
            for ly in 4..12usize {
                for lx in 4..12usize {
                    let x = px * 16 + lx;
                    let y = py * 16 + ly;
                    let idx = (y * 64 + x) * 4;
                    let shade = if ((lx + ly) & 3) == 0 { 205 } else { 235 };
                    rgba[idx..idx + 4].copy_from_slice(&[shade, shade, 245, 255]);
                }
            }
        }
    }
    // SAFETY: forwarded from caller.
    unsafe { upload_rgba_texture(gl, 64, 32, &rgba) }
}

fn build_cloud_pattern(atmosphere: Option<&RuntimeAtmosphereAssets>) -> Vec<[i32; 2]> {
    let mut cells = Vec::new();
    if let Some(tex) = atmosphere.and_then(|a| a.texture(AtmosphereRole::Clouds)) {
        let w = tex.width as usize;
        let h = tex.height as usize;
        for gz in -14..=14i32 {
            for gx in -14..=14i32 {
                let u = ((gx + 16) as usize * 3) % w.max(1);
                let v = ((gz + 16) as usize * 3) % h.max(1);
                let alpha = tex.rgba8.get((v * w + u) * 4 + 3).copied().unwrap_or(0);
                if alpha > 128 {
                    cells.push([gx, gz]);
                }
            }
        }
        if !cells.is_empty() {
            return cells;
        }
    }
    // Procedural Minecraft-like blocky cloud clusters when clouds.png is absent.
    for gz in -14..=14i32 {
        for gx in -14..=14i32 {
            let a = (gx as f32 * 0.42).sin() + (gz as f32 * 0.37).cos();
            let b = ((gx + gz) as f32 * 0.25).sin();
            if a + b > 0.55 && (((gx * 73) ^ (gz * 139)) & 3) != 0 {
                cells.push([gx, gz]);
            }
        }
    }
    let _ = TAU;
    cells
}

unsafe fn link_program(
    gl: &glow::Context,
    vert: &str,
    frag: &str,
) -> Result<glow::Program, String> {
    // SAFETY: compiles and links GLES 3.0 shaders on active context.
    unsafe {
        let program = gl.create_program()?;
        for (kind, src) in [(glow::VERTEX_SHADER, vert), (glow::FRAGMENT_SHADER, frag)] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, src);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let log = gl.get_shader_info_log(shader);
                gl.delete_shader(shader);
                gl.delete_program(program);
                return Err(format!("sky shader compile failed: {log}"));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("sky shader link failed: {log}"));
        }
        Ok(program)
    }
}
