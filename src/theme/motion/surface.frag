in vec2 uv;
in vec4 tint;
uniform sampler2D artwork;
out vec4 color;

void main() {
    color = texture(artwork, uv) * tint;
    // Match egui_glow's default sub-byte dithering at the transition
    // between the still painting and the animated overlay.
    float noise = fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715)));
    color.rgb += (fract(52.9829189 * noise) - 0.5) * (0.95 / 255.0);
}
