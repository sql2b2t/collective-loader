// The fog and the ambient light vary slowly. Sample them on a fixed grid
// and interpolate the result across pixels, independent of display DPI.
uniform vec2 u_res;
uniform float u_time;
uniform vec3 u_bg;
uniform vec3 u_surface;
uniform vec3 u_accent;
uniform vec2 u_mouse;
uniform float u_pulse;
uniform vec2 u_scene;
uniform vec4 u_scene_uv;

float hash12(vec2 p) {
    vec3 v = fract(vec3(p.xyx) * 0.1031);
    v += dot(v, v.yzx + 33.33);
    return fract((v.x + v.y) * v.z);
}

float valueNoise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash12(i), hash12(i + vec2(1.0, 0.0)), u.x),
               mix(hash12(i + vec2(0.0, 1.0)), hash12(i + vec2(1.0)), u.x), u.y);
}

float fbm(vec2 p) {
    float v = 0.0;
    float a = 0.5;
    mat2 rot = mat2(0.8, -0.6, 0.6, 0.8);
    for (int i = 0; i < 4; i++) {
        v += a * valueNoise(p);
        p = rot * p * 2.02;
        a *= 0.5;
    }
    return v;
}

vec4 backdrop(vec2 uv) {
    float t = u_time * 0.22;
    float aspect = u_res.x / max(u_res.y, 1.0);
    vec2 p = (uv - 0.5) * vec2(aspect, 1.0);
    float n1 = fbm(p * 2.6 + vec2(t * 0.45, -t * 0.30));
    float n2 = fbm(p * 3.8 - vec2(t * 0.25, t * 0.40) + n1 * 0.8);
    float ribbon = smoothstep(0.32, 0.82, n2);
    float hero = length((uv - vec2(0.5, 0.145)) * vec2(1.0, 1.35));
    float mouse = length((uv - u_mouse) * vec2(1.0, 1.0 / aspect));
    float glow = exp(-hero * 5.2) * (0.20 + 0.14 * u_pulse)
               + exp(-mouse * 4.5) * (0.05 + 0.08 * u_pulse);
    vec3 color = mix(u_bg, u_surface, ribbon * 0.42);
    color = mix(color, u_accent, ribbon * (0.065 + 0.05 * u_pulse) + glow);
    // Fold the desktop's 96.5% opaque surface into the same pass.
    return vec4(mix(u_bg, color, 0.035), 1.0);
}

vec4 landscape(vec2 uv) {
    float effect;
    vec3 tint;
    if (u_scene.x < 1.5) {
        float n = fbm(uv * vec2(5.2, 9.0) + vec2(u_time * 0.012, 0.0));
        float n2 = fbm(uv * vec2(8.5, 13.0) - vec2(u_time * 0.008, 1.3));
        float band = smoothstep(0.26, 0.48, uv.y) * (1.0 - smoothstep(0.78, 0.98, uv.y));
        effect = smoothstep(0.40, 0.76, n * 0.7 + n2 * 0.3) * band * 0.23;
        tint = vec3(0.91, 0.88, 0.94);
    } else if (u_scene.x < 2.5) {
        vec2 d = (uv - vec2(0.36, 0.70)) * vec2(1.0, 0.66);
        float canopy = 0.45 + 0.55 * fbm(uv * vec2(11.0, 8.0) + vec2(u_time * 0.01, 0.0));
        effect = canopy * exp(-length(d) * 2.2) * 0.25;
        tint = vec3(1.0, 0.82, 0.63);
    } else {
        float n = fbm(uv * vec2(5.0, 8.0) + vec2(u_time * 0.012, u_time * 0.004));
        float n2 = fbm(uv * vec2(8.0, 12.0) + vec2(-u_time * 0.018, 2.4 + u_time * 0.006));
        float low = smoothstep(0.34, 0.72, uv.y);
        float high = smoothstep(0.13, 0.47, uv.y) * (1.0 - smoothstep(0.78, 1.0, uv.y));
        effect = smoothstep(0.37, 0.72, n) * low * 0.18 + smoothstep(0.40, 0.76, n2) * high * 0.15;
        tint = vec3(0.82, 0.90, 0.92);
    }
    return vec4(tint, 1.0) * clamp(effect * u_scene.y, 0.0, 0.55);
}

void main() {
    gl_Position = vec4(a_pos, 0.0, 1.0);
    v_uv = a_pos * vec2(0.5, -0.5) + 0.5;
    if (u_scene.x < 0.5) {
        v_color = backdrop(v_uv);
    } else {
        v_color = landscape(mix(u_scene_uv.xy, u_scene_uv.zw, v_uv));
    }
}
