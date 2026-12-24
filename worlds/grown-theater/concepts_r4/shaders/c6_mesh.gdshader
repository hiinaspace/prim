shader_type spatial;
render_mode cull_back, diffuse_burley;
uniform float c_glow = 0.06;
varying vec3 wp;
float h13(vec3 p){ p = fract(p * 0.1031); p += dot(p, p.zyx + 31.32); return fract((p.x + p.y) * p.z); }
float vn(vec3 x){ vec3 i = floor(x), f = fract(x); f = f*f*(3.0-2.0*f);
	return mix(mix(mix(h13(i),h13(i+vec3(1,0,0)),f.x),mix(h13(i+vec3(0,1,0)),h13(i+vec3(1,1,0)),f.x),f.y),mix(mix(h13(i+vec3(0,0,1)),h13(i+vec3(1,0,1)),f.x),mix(h13(i+vec3(0,1,1)),h13(i+vec3(1,1,1)),f.x),f.y),f.z); }
void vertex(){ wp = (MODEL_MATRIX * vec4(VERTEX,1.0)).xyz; }
void fragment(){
	float e = UV.x, old = UV.y, k = COLOR.r * 12.0;
	vec3 rock = vec3(0.155, 0.165, 0.165);
	// tint by which of the twelve directions the tile points: the order in the tiling shows as a faint second pattern
	vec3 tint = mix(vec3(0.215, 0.205, 0.18), vec3(0.135, 0.165, 0.165), 0.5 + 0.5 * cos(k * TAU / 6.0));
	tint = mix(tint, vec3(0.20, 0.135, 0.105), 0.45 * smoothstep(0.6, 1.0, cos(k * TAU / 12.0)));
	vec3 col = mix(vec3(0.27, 0.275, 0.25), tint, smoothstep(-0.25, 0.45, old));
	float g = vn(wp * 60.0) * 0.6 + vn(wp * 190.0) * 0.4;
	float ring = 0.5 + 0.5 * sin(e * 34.0 + g * 2.0);
	ALBEDO = mix(rock, col, 0.88) * mix(0.75, 1.1, g) * mix(0.88, 1.0, ring) * mix(0.55, 1.0, smoothstep(0.0, 0.4, e)) * mix(0.8, 1.15, COLOR.g);
	ROUGHNESS = mix(0.8, 0.56, smoothstep(0.3, 1.0, e)); SPECULAR = 0.35;
	float young = pow(1.0 - smoothstep(0.0, 0.6, old), 1.5);
	EMISSION = vec3(0.40, 0.78, 0.66) * young * (0.35 + 0.65 * smoothstep(0.2, 1.0, e)) * c_glow;
}
