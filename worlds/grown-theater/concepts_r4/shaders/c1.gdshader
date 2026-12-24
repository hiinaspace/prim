uniform sampler2D c_mask : filter_linear_mipmap, repeat_disable;
uniform sampler2D c_rec : filter_linear_mipmap_anisotropic, repeat_disable; // sqrt(rgb) of each lamination, a = how much it still glows
uniform sampler2D c_rel : filter_linear_mipmap_anisotropic, repeat_disable; // r = hardness, for the differential erosion
uniform float c_glow = 0.05;
//---FRAGMENT---
			{
				float inside = step(0.0, UV2.x) * step(UV2.x, 1.0);
				vec4 cm = texture(c_mask, UV);
				vec4 rec = texture(c_rec, vec2(UV2.x, 0.5));
				float k = inside * cm.r;
				vec3 pig = rec.rgb * rec.rgb;
				float lum = dot(alb, vec3(0.333)) / 0.155;
				ALBEDO = mix(ALBEDO, pig * mix(0.75, lum, 0.7), k);
				float hard = texture(c_rel, vec2(UV2.x, 0.5)).r;
				float px = length(fwidth(v_world_pos));
				float det = 1.0 - smoothstep(0.004, 0.014, px);
				vec3 dpx = dFdx(v_world_pos), dpy = dFdy(v_world_pos);
				float h = hard * 0.0022;
				vec3 r1 = cross(dpy, n_w), r2 = cross(n_w, dpx);
				float dt = dot(dpx, r1);
				vec3 sg = sign(dt) * (dFdx(h) * r1 + dFdy(h) * r2) / max(abs(dt), 1e-9);
				n_w = normalize(n_w - clamp(sg, vec3(-0.8), vec3(0.8)) * k * det);
				ROUGHNESS = mix(ROUGHNESS, 0.72 + 0.2 * hard, k);
				EMISSION += mix(pig * 2.2, vec3(0.62, 0.50, 0.36), smoothstep(0.35, 0.9, rec.a)) * rec.a * (inside * smoothstep(0.0, 0.5, cm.r) * c_glow) * mix(0.4, 1.0, cm.g);
			}
