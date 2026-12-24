shader_type spatial;
render_mode cull_back, diffuse_burley;
uniform float c_glow = 0.05;
varying vec3 wp; varying vec3 wn;
float h13(vec3 p){ p = fract(p * 0.1031); p += dot(p, p.zyx + 31.32); return fract((p.x + p.y) * p.z); }
float vn(vec3 x){ vec3 i = floor(x), f = fract(x); f = f*f*(3.0-2.0*f);
	return mix(mix(mix(h13(i),h13(i+vec3(1,0,0)),f.x),mix(h13(i+vec3(0,1,0)),h13(i+vec3(1,1,0)),f.x),f.y),mix(mix(h13(i+vec3(0,0,1)),h13(i+vec3(1,0,1)),f.x),mix(h13(i+vec3(0,1,1)),h13(i+vec3(1,1,1)),f.x),f.y),f.z); }
void vertex(){ wp = (MODEL_MATRIX * vec4(VERTEX,1.0)).xyz; wn = normalize(MODEL_NORMAL_MATRIX * NORMAL); }
// fibres: noise stretched along the main stress direction
float fib(vec3 p, vec3 d){ vec3 q = p - d * dot(p, d) * 0.93; return vn(q * 46.0) * 0.6 + vn(q * 110.0) * 0.4; }
void fragment(){
	vec3 d = normalize(COLOR.rgb * 2.0 - 1.0 + 1e-4);
	float work = COLOR.a, contact = 1.0 - smoothstep(0.02, 0.22, UV.x);
	float px = length(fwidth(wp)), det = 1.0 - smoothstep(0.004, 0.016, px);
	float f = fib(wp, d), e = 0.004;
	vec3 gr = vec3(fib(wp+vec3(e,0,0),d), fib(wp+vec3(0,e,0),d), fib(wp+vec3(0,0,e),d)) - f;
	vec3 n = normalize(normalize(wn) - (gr - wn * dot(gr, wn)) / e * 0.0065 * det);
	vec3 bone = mix(vec3(0.33, 0.30, 0.25), vec3(0.22, 0.215, 0.20), vn(wp * 3.0));
	vec3 rock = vec3(0.155, 0.16, 0.165);
	ALBEDO = mix(bone, rock, contact * 0.85) * mix(0.72, 1.12, f);
	ROUGHNESS = 0.78; SPECULAR = 0.3;
	EMISSION = vec3(0.95, 0.52, 0.24) * smoothstep(0.35, 1.0, work) * smoothstep(0.52, 0.30, f) * c_glow;
	NORMAL = normalize((VIEW_MATRIX * vec4(n, 0.0)).xyz);
}
