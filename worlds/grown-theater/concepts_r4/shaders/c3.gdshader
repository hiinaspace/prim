uniform sampler2D c_pore : filter_linear_mipmap, repeat_disable; // r = porosity - 0.5
uniform float c_glow = 0.1;
uniform float c_cell = 0.085; // lattice period, metres
float lattice(vec3 p, float open) {
	// gyroid sheet, warped slowly so no two cells match; `open` thins the walls. Returns metres to the wall (approximate).
	vec3 q = p + 0.35 * c_cell * sin(p.yzx * (2.1 / c_cell) * 0.35 + 1.7);
	vec3 a = q * (TAU / c_cell);
	float gy = dot(sin(a), cos(a.yzx));
	float net = gy + mix(1.55, -0.15, open);            // network gyroid: struts, not sheets
	return -net * c_cell / (TAU * 1.6);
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
					for (int i = 0; i < 40; i++) {
						p = v_world_pos + rd * t;
						depth = t * cosv;
						open = clamp(por * 1.7 + depth * 1.5, 0.0, 1.0) * smoothstep(0.0, 0.10, por);
						d = lattice(p, open);
						if (d < 0.0006) { hit = true; break; }
						t += max(d * 0.8, 0.0012);
						if (depth > 0.20) break;
					}
					float fd = clamp(depth / 0.20, 0.0, 1.0);
					vec3 bone = vec3(0.30, 0.285, 0.25);
					if (hit) {
						float e = 0.0015;
						vec3 g = vec3(lattice(p + vec3(e, 0, 0), open) - d, lattice(p + vec3(0, e, 0), open) - d, lattice(p + vec3(0, 0, e), open) - d);
						vec3 n_l = normalize(g + 1e-7);
						float cut = 1.0 - smoothstep(0.0, 0.004, t);   // the broken face itself: flat, keeps the rock's own normal
						n_w = normalize(mix(n_l, n_w, cut));
						float occ = exp(-depth * 13.0);
						ALBEDO = mix(alb, bone, smoothstep(0.02, 0.2, por)) * mix(0.10, 1.0, occ);
						AO = min(AO, mix(0.25, 1.0, occ));
					} else {
						ALBEDO = vec3(0.004);
						SPECULAR = 0.0;
					}
					ROUGHNESS = 0.8;
					EMISSION += mix(vec3(0.75, 0.42, 0.20), vec3(0.30, 0.62, 0.58), smoothstep(0.2, 0.9, fd)) * c_glow * smoothstep(0.12, 0.85, fd) * smoothstep(0.0, 0.25, por);
				}
			}
