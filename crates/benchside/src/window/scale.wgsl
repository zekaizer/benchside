// Draws a rectangle of the RGB frame into the viewport with a cubic filter
// (Keys, a = -0.5: Catmull-Rom). At one frame pixel per output pixel it
// returns the pixels unchanged.

struct Params {
  // In frame pixels.
  origin: vec2<f32>,
  size: vec2<f32>,
  // The first and the last pixel to use.
  first: vec2<f32>,
  last: vec2<f32>,
  // Not 0: repeat the pixels, which cover whole pixels of the output.
  repeat: f32,
};

@group(0) @binding(0) var rgb: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;

struct Corner {
  @builtin(position) at: vec4<f32>,
  // 0..1 over the viewport, from its top left.
  @location(0) part: vec2<f32>,
};

@vertex
fn corner(@builtin(vertex_index) i: u32) -> Corner {
  let p = vec2(f32(i & 1u) * 2.0, f32(i >> 1u) * 2.0);
  return Corner(vec4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0), p);
}

fn keys(distance: f32) -> f32 {
  let d = abs(distance);
  if (d < 1.0) { return (1.5 * d - 2.5) * d * d + 1.0; }
  if (d < 2.0) { return ((-0.5 * d + 2.5) * d - 4.0) * d + 2.0; }
  return 0.0;
}

@fragment
fn resample(in: Corner) -> @location(0) vec4<f32> {
  if (params.repeat != 0.0) {
    let pixel = clamp(floor(params.origin + in.part * params.size), params.first, params.last);
    return vec4(textureLoad(rgb, vec2<i32>(pixel), 0).rgb, 1.0);
  }
  // In units where pixel centres are whole numbers.
  let at = params.origin + in.part * params.size - 0.5;
  let base = floor(at);
  var sum = vec3(0.0);
  for (var row = -1; row <= 2; row++) {
    for (var column = -1; column <= 2; column++) {
      let p = base + vec2(f32(column), f32(row));
      let weight = keys(at.x - p.x) * keys(at.y - p.y);
      // The edge pixels repeat outside the rectangle.
      sum += weight * textureLoad(rgb, vec2<i32>(clamp(p, params.first, params.last)), 0).rgb;
    }
  }
  return vec4(clamp(sum, vec3(0.0), vec3(1.0)), 1.0);
}
