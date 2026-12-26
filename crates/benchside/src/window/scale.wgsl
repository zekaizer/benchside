// Draws a rectangle of the RGB frame into the viewport with a cubic filter
// (Keys, a = -0.5: Catmull-Rom). At one frame pixel per output pixel it
// returns the pixels unchanged. Where the picture gets smaller, the filter gets
// wider, so that no pixel is left out.

struct Params {
  // In frame pixels.
  origin: vec2<f32>,
  size: vec2<f32>,
  // The first and the last pixel to use.
  first: vec2<f32>,
  last: vec2<f32>,
  // Output pixels per frame pixel, at most 1.
  scale: vec2<f32>,
  // Not 0: repeat the pixels, which cover whole pixels of the output.
  repeat: f32,
};

@group(0) @binding(0) var rgb: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var linear: sampler;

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
  // Two frame pixels that are at most one of the output are read as their mean,
  // which the sampler gives between them: else a small picture takes long.
  let step = select(vec2(1.0), vec2(2.0), params.scale <= vec2(0.5));
  let start = (step - 1.0) / 2.0;
  let pairs = any(step > vec2(1.0));
  let extent = vec2<f32>(textureDimensions(rgb));
  // The filter ends 2 output pixels away, or 2 frame pixels if those are larger.
  let low = vec2<i32>(floor((at - start - 2.0 / params.scale) / step)) + 1;
  let high = vec2<i32>(floor((at - start + 2.0 / params.scale) / step));
  var sum = vec3(0.0);
  var total = 0.0;
  for (var row = low.y; row <= high.y; row++) {
    let y = f32(row) * step.y + start.y;
    let down = keys((at.y - y) * params.scale.y);
    for (var column = low.x; column <= high.x; column++) {
      let x = f32(column) * step.x + start.x;
      let weight = keys((at.x - x) * params.scale.x) * down;
      // The edge pixels repeat outside the rectangle.
      let p = clamp(vec2(x, y), params.first, params.last);
      if (pairs) {
        sum += weight * textureSampleLevel(rgb, linear, (p + 0.5) / extent, 0.0).rgb;
      } else {
        sum += weight * textureLoad(rgb, vec2<i32>(p), 0).rgb;
      }
      total += weight;
    }
  }
  // Unless it is wider, the total is 1, and a division could only round.
  if (any(params.scale < vec2(1.0))) { sum /= total; }
  return vec4(clamp(sum, vec3(0.0), vec3(1.0)), 1.0);
}
