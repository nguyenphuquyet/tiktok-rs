# Native Video Rendering

> **V1 — retained as input.** The rendering contract remains valid; the engine choice is now
> `ADR-0013-media-backend-strategy.md` and the v1 frame path is
> `NATIVE_MEDIA_ARCHITECTURE.md` §4.

**Observed:** 2026-12-14. **Scope:** how a decoded frame becomes pixels on screen inside the app's
own UI, without a child window and without a browser engine. Complements
`MEDIA_PIPELINE_ARCHITECTURE.md` (which covers timing and buffering).

---

## 1. The three possible integrations

| Integration | Mechanism | Verdict |
|---|---|---|
| **A. Render into our texture** | engine draws into a D3D11/GL texture we own; UI samples it | **chosen** |
| B. Engine draws into a child window (`wid`/HWND) | OS composites two surfaces | rejected (clipping, scaling, no overlays, mpv discourages it) |
| C. CPU frames → RGBA → upload | decode to system memory, convert, `write_texture` | fallback only (p03: 4–16 ms/frame just to convert) |

`[F]` mpv's `render.h` states the render API is recommended over window embedding precisely
because embedding "can cause various issues, especially with GUI toolkits and certain platforms",
and lists D3D11, OpenGL, and a slow software backend.

---

## 2. Windows: D3D11 shared texture

```
mpv core ──decode (D3D11VA)──► NV12 texture in mpv's device
                                   │
                    mpv_render_context_render(ctx,
                        MPV_RENDER_API_TYPE_D3D11,
                        D3D11_FBO = our RTV,
                        RENDERER = "gpu-next")
                                   │
                                   ▼
                     our D3D11 texture (BGRA or NV12)
                                   │
                     shared handle (NT handle) or same device
                                   ▼
                  wgpu / egui / Slint renderer samples it
```

Key decisions:

1. **One D3D11 device.** Create the device ourselves, pass it to mpv via
   `MPV_RENDER_PARAM_D3D11_INIT_PARAMS`, and also use it for the UI renderer. Sharing one device
   avoids a cross-device copy, which is the difference between zero-copy and a 8 MB/frame
   `CopyResource`. `[F]` the parameter exists; `[H]` (H) mpv accepts an existing device.
2. **Flip model swapchain.** `DXGI_SWAP_EFFECT_FLIP_DISCARD`, 2–3 buffers, `DXGI_SCALING_NONE`,
   which is what modern Windows compositors expect and what avoids the DWM blit.
3. **Colour space.** BT.709 limited range for SDR; pass the video's primaries/transfer to the
   shader rather than assuming sRGB. `[F]` BT.601/709/2020 differ visibly on skin tones.
4. **Device loss.** Handle `DXGI_ERROR_DEVICE_REMOVED` by recreating device + render context and
   resuming at the last position; never leave a frozen frame.

`[H]` (M) On the research host's GeForce GT 420 (Fermi, D3D11 feature level 11_0), NV12 shader
sampling and D3D11VA are available but slow; every number from this machine would understate a
modern GPU. This is why no GPU benchmark is claimed.

---

## 3. Sampling YUV on the GPU (why CPU conversion is the wrong default)

The decoder produces **NV12** (one luma plane + one interleaved chroma plane). Converting it to
RGBA on the CPU costs what p03 measured:

| Resolution | scalar | 4-thread banded |
|---|---|---|
| 720×1280 | 7.25 ms (138 fps ceiling) | 2.11 ms (473 fps) |
| 1080×1920 | 16.39 ms (61 fps) | 4.18 ms (239 fps) |
| 1440×2560 | 29.10 ms (34 fps) | 8.47 ms (118 fps) |

At 1080×1920/60 the scalar path consumes the entire frame budget. The correct path is a fragment
shader that samples the two planes and does the matrix in the GPU:

```wgsl
// Sketch, not production code.
@group(0) @binding(0) var tex_y: texture_2d<f32>;
@group(0) @binding(1) var tex_uv: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

fn yuv_to_rgb(y: f32, u: f32, v: f32) -> vec3<f32> {
    // BT.709 limited range (video range 16..235 / 16..240).
    let yy = (y * 255.0 - 16.0) / 219.0;
    let uu = (u * 255.0 - 128.0) / 224.0;
    let vv = (v * 255.0 - 128.0) / 224.0;
    return vec3<f32>(
        yy + 1.5748 * vv,
        yy - 0.1873 * uu - 0.4681 * vv,
        yy + 1.8556 * uu,
    );
}
```

`[F]` The constants are the standard BT.709 limited-range matrix. `[A]` (M) The exact
primaries/range should come from the container/decoder metadata, not be hardcoded; the sketch
shows the shape, not the final shader.

**Two upload paths must exist** (p03 conclusion 3):

| Path | When | Cost |
|---|---|---|
| **NV12 two-plane** | decoder/engine can hand a GPU texture or a system NV12 buffer | one or two `write_texture`/`copy` per frame; no CPU colour math |
| **RGBA staging** | driver or engine only produces RGBA, or filters/effects are applied | one `write_texture` of W×H×4; CPU conversion only if the source is YUV |

Design the `VideoFrame` type so the renderer can accept either without knowing the decoder:

```rust
pub enum VideoFrame {
    Nv12 { y: Plane, uv: Plane, stride: u32, colour: ColourSpace },
    Rgba { pixels: Plane, stride: u32, colour: ColourSpace },
    GpuTexture { handle: SharedHandle, format: TextureFormat },
}
```

---

## 4. Frame handoff: triple buffer (measured free)

```
   producer (render thread)          consumer (UI thread)
        │                                  │
        ▼                                  ▼
  [ back ][ middle ][ front ]  ◄── take newest published generation
        │                                  │
        └──── publish: generation++ ───────┘
```

p03 implemented exactly this and measured **< 1 ns/frame** over 10,000 frames
(`prototypes/p03_frame_path`). A mutex+condvar or a channel-of-frames would add latency and
allocations for no benefit; a generation counter plus three buffers is sufficient.

Rules:

1. Buffers are allocated per resolution, not per frame.
2. The consumer may skip generations; only the newest complete frame is drawn.
3. `report_swap` (mpv) is called by the consumer after presenting, which improves pacing.
4. No buffer is written while it is front; that is the entire correctness argument of a triple
   buffer, and it is why a double buffer is not enough (it forces a wait).

---

## 5. Scaling, aspect, and the 9:16 problem

`[F]` TikTok's canonical frame is 1080×1920 (9:16). Desktop windows are usually 16:9. Three
presentation modes, all needed:

| Mode | Behaviour |
|---|---|
| **Fit** | letterbox; full frame visible; black bars left/right |
| **Fill** | crop top/bottom (or sides) to fill; what the mobile app effectively does |
| **Original** | 1:1 pixels when the window is large enough; enables pixel-peeping |

Implementation `[A]` (M): do the crop in the vertex/UV transform, not by re-uploading a cropped
texture. Sample with a linear filter and a clamp-to-edge sampler; add a half-texel inset to avoid
bleeding the chroma plane at the edges.

**Rotation `[F]`:** phone-shot video can carry a rotation matrix (90/180/270). The renderer must
apply it; mpv can also do it. Pick one owner — doing it in both rotates twice.

---

## 6. Overlays and UI compositing

Because frames are a texture, overlays are ordinary UI:

* progress bar, captions, author chip, like counts — drawn by the UI toolkit on top;
* a blurred poster while buffering — sample the cover texture with a separable blur;
* transitions between items — animate texture position/alpha, not the video surface.

`[F]` This is the main functional advantage over the embed player: the embed is an opaque iframe,
so nothing can be drawn over it and nothing can be cached offline.

---

## 7. Platform matrix

| Platform | Engine backend | UI renderer | Notes |
|---|---|---|---|
| Windows 10/11 | `MPV_RENDER_API_TYPE_D3D11` | wgpu (DX12) or D3D11 | one device preferred; flip-model swapchain; DXVA/D3D11VA decode |
| macOS 12+ | `MPV_RENDER_API_TYPE_OPENGL` | wgpu (Metal) via GL→IOSurface, or a Metal path | `CVPixelBuffer`/IOSurface sharing is the zero-copy route; VideoToolbox decode `[H]` (M) |
| Linux (X11/Wayland) | `MPV_RENDER_API_TYPE_OPENGL` | wgpu (Vulkan) or GL | VA-API decode; dmabuf import is the zero-copy route on Wayland `[H]` (M) |

`[F]` Only D3D11/OpenGL/SW are defined render API backends; there is no Metal or Vulkan render
API in `render.h`. On macOS/Linux the texture therefore arrives via GL and must be shared with a
Metal/Vulkan renderer (IOSurface/dmabuf), or the UI must render with GL. **This is the single
biggest portability risk in the rendering design and is called out again in `ADR-0005`.**

---

## 8. Performance budget

At 1080×1920/60 the 16.7 ms budget is spent roughly as:

| Stage | Budget | Basis |
|---|---|---|
| Demux + decode (hardware) | 1–3 ms | `[H]` (M) typical for 1080p60 H.264 |
| Decode → texture (zero-copy) | ~0 ms | `[F]` render API with dr |
| Decode → system NV12 → upload | 2–4 ms | `[A]` (M) 3.1 MB/frame, PCIe-bound |
| Decode → CPU RGBA → upload | 16.4 + 4 ms | `[F]` p03 + `[A]` upload |
| YUV→RGB in shader | < 1 ms | `[H]` (H) trivial ALU per pixel |
| UI compositing | 1–2 ms | `[H]` (M) |
| Handoff | ~0 ms | `[F]` p03 |

The table is the argument for §3: the only row that can consume the frame budget is CPU
conversion, and it is avoidable.

---

## 9. Testing strategy

1. **Colour bars + skin tones** through the real decoder/shader; compare against a reference
   render. Colour bugs are invisible on synthetic grey frames.
2. **1080×1920/60 for 10 minutes** on the weakest supported GPU; assert no dropped frames beyond
   a threshold and no drift.
3. **Device loss**: disable the GPU in Device Manager while playing; assert recovery.
4. **Resolution change mid-playback** (adaptive stream): assert the triple ring reallocates once
   and no frame is torn.
5. **HDR→SDR**: at least do not render HDR as washed-out SDR silently; tone-map or refuse.
6. **Rotation metadata**: 90/180/270 fixtures.
7. **Window resize / DPI change** during playback: mpv reconfigures on target-size change
   (`render.h`), so this must be a no-op in our code beyond re-creating the FBO.

---

## 10. Conclusion

Native rendering is **FEASIBLE** and well understood: one GPU device, one render thread, a
triple-buffered texture, and a shader that samples NV12. p03 removes the "can the CPU afford it"
objection and shows why the CPU should not be asked to. The open risks are not algorithmic —
they are platform interop (GL→Metal/Vulkan on macOS/Linux) and hardware decode on old GPUs, both
of which need a spike before production commitment.
