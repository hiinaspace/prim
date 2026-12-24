shader_type spatial;
render_mode cull_back, diffuse_burley;
uniform float c_glow = 0.05;
varying vec3 wp; varying vec3 wn;
float h13(vec3 p){ p = fract(p * 0.1031); p += dot(p, p.zyx + 31.32); return fract((p.x + p.y) * p.z); }
float vn(vec3 x){ vec3 i = floor(x), f = fract(x); f = f*f*(3.0-2.0*f);
	return mix(mix(mix(h13(i),h13(i+vec3(1,0,0)),f.x),mix(h13(i+vec3(0,1,0)),h13(i+vec3(1,1,0)),f.x),f.y),mix(mix(h13(i+vec3(0,0,1)),h13(i+vec3(1,0,1)),f.x),mix(h13(i+vec3(0,1,1)),h13(i+vec3(1,1,1)),f.x),f.y),f.z); }
void vertex(){ wp = (MODEL_MATRIX * vec4(VERTEX,1.0)).xyz; wn = normalize(MODEL_NORMAL_MATRIX * NORMAL); }
// fibres: noise stretched along the main stress direction
float fib(vec3 p, vec3 d){ vec3 q = p - d * dot(p, d) * 0.93; return vn(q * 21.0) * 0.65 + vn(q * 58.0) * 0.35; }
void fragment(){
	vec3 d = normalize(COLOR.rgb * 2.0 - 1.0 + 1e-4);
	float work = COLOR.a, contact = 1.0 - smoothstep(0.02, 0.22, UV.x);
	float px = length(fwidth(wp)), det = 1.0 - smoothstep(0.004, 0.016, px);
	float f = fib(wp, d), e = 0.004;
	vec3 gr = vec3(fib(wp+vec3(e,0,0),d), fib(wp+vec3(0,e,0),d), fib(wp+vec3(0,0,e),d)) - f;
	vec3 n = normalize(normalize(wn) - (gr - wn * dot(gr, wn)) / e * 0.0045 * det);
	vec3 bone = mix(vec3(0.27, 0.262, 0.24), vec3(0.19, 0.195, 0.19), vn(wp * 3.0));
	vec3 rock = vec3(0.155, 0.16, 0.165);
	ALBEDO = mix(bone, rock, contact * 0.85) * mix(0.85, 1.08, f);
	ROUGHNESS = 0.78; SPECULAR = 0.3;
	EMISSION = vec3(0.62, 0.70, 0.56) * smoothstep(0.0, 1.0, work) * (1.0 - contact) * c_glow * 0.07;
	NORMAL = normalize((VIEW_MATRIX * vec4(n, 0.0)).xyz);
}
