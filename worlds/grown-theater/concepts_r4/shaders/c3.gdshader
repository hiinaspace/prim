uniform sampler2D c_pore : filter_linear_mipmap, repeat_disable; // r = porosity - 0.5
uniform float c_glow = 0.1;
uniform float c_cell = 0.085; // lattice period, metres
// Spinodal field: twelve plane waves of one wavelength in fixed random directions, squeezed a little along the bedding. Like a gyroid it splits space
// into two connected halves, but it never repeats (bone-implant "spinodoids" use the same construction). Returns metres to the wall (approximate).
const vec3 BEDN = vec3(-0.3697, 0.7579, 0.5375);
const vec4 WV[12] = { vec4(0.31, 0.92, -0.24, 1.1), vec4(-0.78, 0.21, 0.59, 4.0), vec4(0.64, -0.35, 0.68, 2.3), vec4(0.05, 0.44, 0.90, 5.2),
	vec4(-0.52, -0.80, 0.30, 0.4), vec4(0.94, 0.28, 0.18, 3.3), vec4(-0.15, 0.67, -0.73, 1.9), vec4(0.71, 0.70, -0.08, 5.9),
	vec4(-0.90, 0.40, -0.15, 2.8), vec4(0.42, -0.12, -0.90, 0.9), vec4(-0.33, -0.55, -0.77, 4.6), vec4(0.17, -0.97, 0.16, 3.7) };
float lattice(vec3 p, float open) {
	vec3 q = (p + BEDN * dot(p, BEDN) * 0.55) * (TAU / c_cell);
	float f = 0.0;
	for (int i = 0; i < 12; i++) f += cos(dot(q, WV[i].xyz) + WV[i].w);
	f *= 0.40825;                                         // unit variance
	return (f - mix(2.6, -0.55, open)) * c_cell / (TAU * 1.25); // rock where f is below the level; open lowers it
}
//---FRAGMENT---
			{
				float por = (texture(c_pore, UV).r - 0.5) * 2.0;
				if (por > 0.0) {
					vec3 cam_w = (INV_VIEW_MATRIX * vec4(0.0, 0.0, 0.0, 1.0)).xyz;
					vec3 rd = normalize(v_world_pos - cam_w);
					float cosv = max(-dot(rd, wn_geo), 0.12);
					float t = 0.0, d = 0.0, depth = 0.0;
					bool hit = false;
					vec3 p = v_world_pos;
					float open = 0.0;
					for (int i = 0; i < 48; i++) {
						p = v_world_pos + rd * t;
						depth = t * cosv;
						open = clamp(por * 1.7 + depth * 1.5, 0.0, 1.0) * smoothstep(0.0, 0.10, por);
						d = lattice(p, open);
						if (d < 0.0006) { hit = true; break; }
						t += max(d * 0.7, 0.0015);
						if (depth > 0.34) break;
					}
					float fd = clamp(depth / 0.34, 0.0, 1.0);
					vec3 bone = vec3(0.235, 0.225, 0.20);
					if (hit) {
						float e = 0.0015;
						vec3 g = vec3(lattice(p + vec3(e, 0, 0), open) - d, lattice(p + vec3(0, e, 0), open) - d, lattice(p + vec3(0, 0, e), open) - d);
						vec3 n_l = normalize(g + 1e-7);
						float cut = 1.0 - smoothstep(0.0, 0.004, t);   // the broken face itself: flat, keeps the rock's own normal
						n_w = normalize(mix(n_l, n_w, cut));
						float occ = exp(-depth * 7.5);
						ALBEDO = mix(alb, bone, smoothstep(0.02, 0.55, por)) * mix(0.10, 1.0, occ);
						AO = min(AO, mix(0.25, 1.0, occ));
					} else {
						ALBEDO = vec3(0.004);
						SPECULAR = 0.0;
					}
					ROUGHNESS = 0.8;
					EMISSION += mix(vec3(0.75, 0.42, 0.20), vec3(0.30, 0.62, 0.58), smoothstep(0.2, 0.9, fd)) * c_glow * smoothstep(0.12, 0.85, fd) * smoothstep(0.0, 0.25, por);
				}
			}
