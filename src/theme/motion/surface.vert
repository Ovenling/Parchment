// The static grid is shared with aurora.rs and water.rs. Evaluate waves and
// moving folds per vertex so the cost stays independent of display density.
layout(location = 0) in vec4 point; // UV, edge opacity, depth
layout(location = 1) in vec4 extra;
uniform vec4 u_transform;
uniform vec4 u_frame;              // time, intensity, reflection gains
uniform vec2 u_mode;               // surface mode, artwork aspect ratio
out vec2 uv;
out vec4 tint;

void light(vec3 gain, float alpha) {
    // Match the 8-bit premultiplied colors used by egui's CPU meshes.
    tint = min(vec4(1.0), round(vec4(gain, 1.0) * alpha * 255.0) / 255.0);
}

void curtain() {
    bool lively = u_frame.y > 0.5;
    float t = u_frame.x * (lively ? 0.50 : 0.30);
    float strength = lively ? 0.32 : 0.12;
    float brightness = lively ? 0.56 : 0.26;
    float x = point.x;
    float swell = sin(7.4*x - 0.71*t);
    float fold = sin(17.6*x + 1.06*t + 1.24*swell);
    float pleat = sin(31.0*x - 1.2*t + 1.5*fold);
    float ray = sin(131.0*x + 2.27*pleat + 2.74*t);
    float lift = strength * (0.024*swell + 0.013*fold + 0.005*pleat);
    float lean = strength * (0.012*fold + 0.005*pleat);
    float energy = brightness * (0.20*fold + 0.14*swell + 0.074*ray);
    float phase = brightness * (0.5*pleat + 0.5*cos(10.2*x - 0.93*t));
    float altitude = (1.0 - point.w) * (extra.w - extra.z);
    float extent = min(1.0, altitude / 0.07) * point.z * (u_mode.x == 1.0 ? 0.38 : 1.0);
    vec2 shift = vec2(lean * (0.6 + point.w), lift + (point.w - 0.6) * lean);
    uv = clamp(point.xy + extent * shift, extra.xz, extra.yw);
    light(vec3(0.98 + energy) + phase * vec3(0.15, -0.12, 0.094), 0.87 * point.z);
}

void ripples() {
    bool lake = u_mode.x == 3.0;
    float ratio = u_mode.y;
    float t = u_frame.x;
    float angle = point.x * ratio;
    float current = sin(angle * 20.0 - 0.81*t);
    float a = extra.x * 167.0 + angle * 8.0 + 0.87*current - 2.07*t;
    float b = extra.x * 263.0 - angle * 19.0 + 1.3*sin(a) - 2.83*t;
    float c = extra.x * 411.0 + angle * 31.0 + 0.76*sin(b) + 3.26*t;
    vec3 waves = vec3(a, b, c);
    float slope = dot(cos(waves), vec3(0.58, 0.3, 0.12));
    float lift = dot(sin(waves), vec3(0.58, 0.27, 0.15));
    float amplitude = point.z * u_frame.y * (0.48 + 0.52*point.w);
    vec2 scale = lake ? vec2(0.0018, 0.0035) : vec2(0.006, 0.0029);
    uv = clamp(point.xy + scale * vec2(slope / ratio, lift) * amplitude, 0.0, 1.0);
    float gain = 1.0 + amplitude * (0.145*slope + (lake ? 0.066 : 0.05)*cos(c));
    gain *= 1.0 + dot(extra.yz, u_frame.zw);
    light(vec3(gain), point.z * (lake ? 0.92 : 0.83));
}

// Lagoon surf follows the painted beach. The coast grid stores wave
// phase, horizontal position in source pixels and fine ripple phase.
void surf() {
    float t = u_frame.x;
    float strength = u_frame.y;
    float phase = extra.x - 1.67*t + 0.52*sin(extra.y*0.039 + 0.61*t) + 0.013*extra.y;
    float capillary = sin(extra.z - 2.13*t);
    float lift = strength * (0.25 + 0.03*point.w);
    vec2 shift = vec2(0.29*capillary, sin(phase) + 0.15*capillary) * lift;
    uv = clamp(point.xy - shift / vec2(452.0, 801.0), 0.0, 1.0);
    float gain = 1.0 + (cos(phase)*0.054 + capillary*0.018) * strength;
    light(vec3(gain), point.z * 0.86);
}

void main() {
    gl_Position = vec4(u_transform.xy + point.xy * u_transform.zw, 0.0, 1.0);
    if (u_mode.x < 2.0) {
        curtain();
    } else if (u_mode.x == 4.0) {
        surf();
    } else {
        ripples();
    }
}
