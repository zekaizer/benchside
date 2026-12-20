// YUY2 to RGB at the size of the frame. One texel holds two pixels: Y0 U Y1 V.
// ITU-R BT.601, limited range: Y 16..235, U and V 16..240 around 128.

@group(0) @binding(0) var yuy2: texture_2d<u32>;

const KR: f32 = 0.299;
const KB: f32 = 0.114;
const KG: f32 = 1.0 - KR - KB;

@vertex
fn corner(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
  // One triangle that covers the target.
  return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn to_rgb(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
  let pixel = vec2<u32>(at.xy);
  let pair = vec4<f32>(textureLoad(yuy2, vec2(pixel.x / 2u, pixel.y), 0));
  var luma = pair.x;
  if (pixel.x % 2u == 1u) { luma = pair.z; }
  let y = (luma - 16.0) / 219.0;
  let cb = (pair.y - 128.0) / 224.0;
  let cr = (pair.w - 128.0) / 224.0;
  let r = y + 2.0 * (1.0 - KR) * cr;
  let b = y + 2.0 * (1.0 - KB) * cb;
  let g = (y - KR * r - KB * b) / KG;
  return vec4(clamp(vec3(r, g, b), vec3(0.0), vec3(1.0)), 1.0);
}
