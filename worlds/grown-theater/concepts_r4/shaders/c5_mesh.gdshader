shader_type spatial;
render_mode cull_disabled, diffuse_burley;
uniform float c_glow = 0.10;
uniform vec3 c_after = vec3(0.75, 0.55, 0.36); // colour of the last few minutes of film, held in the living rim
varying vec3 wp; varying vec3 pup;
float h11(float p){ p = fract(p * 0.1031); p *= p + 33.33; p *= p + p; return fract(p); }
float n1(float x){ float i = floor(x), f = fract(x); return mix(h11(i), h11(i + 1.0), f * f * (3.0 - 2.0 * f)); }
void vertex(){ wp = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz; pup = normalize(MODEL_NORMAL_MATRIX * NORMAL); }
void fragment(){
	float r = UV2.x, R = UV2.y, id = COLOR.r * 97.0;
	float ragged = (n1(UV.x * 26.0 + id) - 0.5) * 0.010 + (n1(UV.x * 90.0 + id) - 0.5) * 0.004;
	float ring = r / 0.0085 + ragged * 60.0;                    // one zone per spell of light, the same clock on every plate
	float zone = n1(ring);
	vec3 a = vec3(0.31, 0.285, 0.24), b = vec3(0.13, 0.115, 0.10), c = vec3(0.20, 0.23, 0.235);
	vec3 col = mix(b, a, zone); col = mix(col, c, smoothstep(0.55, 0.9, n1(ring * 0.37 + 4.0)) * 0.7);
	float rim = smoothstep(0.80, 0.97, UV.y);
	col = mix(col, vec3(0.46, 0.43, 0.37), rim);
	bool back = dot(normalize((INV_VIEW_MATRIX * vec4(VIEW, 0.0)).xyz), normalize(pup)) < 0.0;
	float gill = 0.5 + 0.5 * sin(UV.x * 150.0 + n1(UV.x * 9.0 + id) * 9.0);
	ALBEDO = back ? vec3(0.21, 0.195, 0.17) * mix(0.35, 1.0, gill) : col * mix(0.45, 1.0, smoothstep(0.0, 0.35, UV.y));
	ROUGHNESS = 0.86; SPECULAR = 0.25;
	BACKLIGHT = vec3(0.10, 0.085, 0.06) * smoothstep(0.3, 1.0, UV.y);
	EMISSION = c_after * c_glow * COLOR.g * (back ? (1.0 - 0.75 * gill) * smoothstep(1.0, 0.25, UV.y) * 1.3 + rim * 0.5 : rim * 0.35);
}
