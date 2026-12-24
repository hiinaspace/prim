uniform sampler2D c_front : filter_linear, repeat_disable; // rg = 16-bit arrival distance (0..0.40 m), b = how far inside the colony's reach
uniform sampler2D c_bands : filter_linear_mipmap_anisotropic, repeat_disable;
uniform float c_glow = 0.15;
//---FRAGMENT---
			{
				vec3 fr = texture(c_front, UV).rgb;
				float d = (fr.r * 255.0 * 256.0 + fr.g * 255.0) / 65535.0;
				float cov = (fr.b - 0.5) * 0.2; // metres inside the edge
				float px = length(fwidth(v_world_pos));
				float w = max(px, 0.002);
				// fine wobble so the bands are not machine-smooth
				vec4 nz = noised3(v_world_pos * 23.0);
				float dd = d + (nz.x - 0.5) * 0.006 / 0.40 + (noised3(v_world_pos * 71.0).x - 0.5) * 0.003 / 0.40;
				vec4 b = textureGrad(c_bands, vec2(dd, 0.5), vec2(min(fwidth(d), 0.02), 0.0), vec2(0.0));
				float k = smoothstep(0.0, w * 1.5, cov);
				vec3 col = b.rgb * b.rgb;
				ALBEDO = mix(ALBEDO, col * 0.66 * mix(0.55, 1.0, smoothstep(0.0, 0.012, cov)), k);
				ROUGHNESS = mix(ROUGHNESS, 0.62, k);
				SPECULAR = mix(SPECULAR, 0.22, k);
				EMISSION += mix(col, vec3(0.30, 0.52, 0.47), 0.55) * (0.35 + 0.65 * smoothstep(0.35, 0.8, b.r)) * smoothstep(0.0, 0.10, cov) * k * c_glow; // translucent stone lit from within: a soft fill, never an outline
				n_w = normalize(mix(n_w, wn_geo, 0.55 * k));
			}
