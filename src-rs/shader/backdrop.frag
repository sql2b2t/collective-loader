uniform vec2 u_res;
uniform float u_radius;
uniform float u_time;
uniform vec2 u_scene;
uniform vec4 u_scene_uv;

void main() {
    // Keep the frame edge and the narrow rays at native resolution.
    vec2 q = abs(v_uv - 0.5) * u_res - u_res * 0.5 + u_radius;
    float dist = min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - u_radius;
    float mask = 1.0 - smoothstep(-0.75, 0.75, dist);
    if (u_scene.x > 1.5 && u_scene.x < 2.5) {
        vec2 uv = mix(u_scene_uv.xy, u_scene_uv.zw, v_uv);
        vec2 d = (uv - vec2(0.36, 0.70)) * vec2(1.0, 0.66);
        float a = atan(d.y, d.x);
        float rays = pow(max(0.0, cos(a * 12.0 + 0.13 * sin(u_time * 0.12))), 12.0);
        rays += 0.45 * pow(max(0.0, cos(a * 19.0 - 0.3)), 18.0);
        mask *= rays;
    }
    OUTPUT_COLOR = v_color * mask;
}
