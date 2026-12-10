// liltoon_cutout.gdshader
//
// Cutout variant: alpha-test discard on per-fragment alpha (post-mask),
// surviving pixels render as alpha-scissor geometry. alpha_to_coverage_and_one
// mirrors Unity/lilToon's Blend Off + AlphaToMask path for MSAA-smoothed
// cutout edges without Godot's extra SrcAlpha color weighting.

shader_type spatial;
// No blend_mix -- declaring any blend_* mode in Godot 4 flags the shader
// as transparent and sends it to the back-to-front-sorted pass instead
// of the depth-tested opaque pass. For cutout we want the opaque pass
// + alpha-aware depth pre-pass.
//
// depth_prepass_alpha enables a separate depth pre-pass that respects
// the alpha discard, so opaque geometry rendered AFTER this material
// correctly depth-tests against it. This is what StandardMaterial3D
// adds in its "Alpha Scissor" transparency mode.
render_mode depth_prepass_alpha, cull_back, ambient_light_disabled, specular_disabled, alpha_to_coverage_and_one;

#if 0
// Doc-only declarations for Godot's inspector. Real uniforms live in
// liltoon_common.gdshaderinc, but Godot extracts /** */ shader-parameter
// help from the top-level .gdshader source.
/** Base tint multiplied with the main texture. */
uniform float _Color;
/** Main albedo texture. Imported Unity textures are sampled with sRGB/source-color decode for Linear BRP parity. */
uniform float _MainTex;
/** Importer flag set when Unity had a main texture assigned. Disable for tint-only materials. */
uniform float _MainTex_Used;
/** Unity texture transform: X/Y are tiling and Z/W are offset. */
uniform float _MainTex_ST;
/** lilToon tone correction: hue shift, saturation, value, and gamma. */
uniform float _MainTexHSVG;
/** Preserved Unity scroll and rotation parameters. Runtime animation is not implemented yet. */
uniform float _MainTex_ScrollRotate;
/** Alpha-test threshold for cutout and outline clipping. */
uniform float _Cutoff;
/** How the alpha mask combines with main texture alpha. */
uniform float _AlphaMaskMode;
/** Alpha mask texture. */
uniform float _AlphaMask;
/** Unity texture transform for the alpha mask: X/Y tiling, Z/W offset. */
uniform float _AlphaMask_ST;
/** Alpha mask scale used by lilToon alpha mask modes. */
uniform float _AlphaMaskScale;
/** Alpha mask offset/value used by lilToon alpha mask modes. */
uniform float _AlphaMaskValue;
/** Enables MSAA alpha-to-coverage in variants that support it. */
uniform float _AlphaToMask;
/** Enables lilToon first and second toon shadow bands. */
uniform float _UseShadow;
/** First toon shadow color. */
uniform float _ShadowColor;
/** Optional first shadow color texture. */
uniform float _ShadowColorTex;
/** Importer flag set when Unity had a shadow color texture assigned. */
uniform float _ShadowColorTex_Used;
/** Strength of the first toon shadow contribution. */
uniform float _ShadowStrength;
/** Mask controlling first toon shadow strength. */
uniform float _ShadowStrengthMask;
/** Mixes the first shadow color toward the main color. */
uniform float _ShadowMainStrength;
/** lilToon shadow border color parameter preserved for compatibility. */
uniform float _ShadowBorderColor;
/** Unity lilToon shadow receive setting. */
uniform float _ShadowReceive;
/** First toon shadow band threshold. */
uniform float _ShadowBorder;
/** First toon shadow band softness. */
uniform float _ShadowBlur;
/** Extra first shadow border range parameter preserved for compatibility. */
uniform float _ShadowBorderRange;
/** Second toon shadow color. */
uniform float _Shadow2ndColor;
/** Optional second shadow color texture. */
uniform float _Shadow2ndColorTex;
/** Importer flag set when Unity had a second shadow color texture assigned. */
uniform float _Shadow2ndColorTex_Used;
/** Receive-shadow participation for the second shadow band. */
uniform float _Shadow2ndReceive;
/** Second toon shadow band threshold. */
uniform float _Shadow2ndBorder;
/** Second toon shadow band softness. */
uniform float _Shadow2ndBlur;
/** Forces backfaces toward the shadow side when enabled. */
uniform float _BackfaceForceShadow;
/** Derivative anti-aliasing width applied to toon ramps. */
uniform float _AAStrength;
/** Enables the first normal map. */
uniform float _UseBumpMap;
/** First normal map. */
uniform float _BumpMap;
/** Unity texture transform for the first normal map. */
uniform float _BumpMap_ST;
/** Strength of the first normal map. */
uniform float _BumpScale;
/** Enables the detail normal map layer. */
uniform float _UseBump2ndMap;
/** Detail normal map multiplied into the first normal map. */
uniform float _Bump2ndMap;
/** Unity texture transform for the detail normal map. */
uniform float _Bump2ndMap_ST;
/** Strength of the detail normal map layer. */
uniform float _Bump2ndScale;
/** Mask controlling detail normal strength. */
uniform float _Bump2ndScaleMask;
/** Unity texture transform for the detail normal strength mask. */
uniform float _Bump2ndScaleMask_ST;
/** Enables lilToon's first MatCap contribution. */
uniform float _UseMatCap;
/** MatCap texture. */
uniform float _MatCapTex;
/** Unity texture transform for the MatCap texture. */
uniform float _MatCapTex_ST;
/** MatCap tint color. */
uniform float _MatCapColor;
/** MatCap blend strength. */
uniform float _MatCapBlend;
/** Mask controlling MatCap blend strength. */
uniform float _MatCapBlendMask;
/** Unity texture transform for the MatCap blend mask. */
uniform float _MatCapBlendMask_ST;
/** Controls how much MatCap UVs blend toward mesh UV1. */
uniform float _MatCapBlendUV1;
/** Lets lighting affect the MatCap contribution. */
uniform float _MatCapEnableLighting;
/** Masks MatCap contribution in shadowed areas. */
uniform float _MatCapShadowMask;
/** Mixes MatCap color toward the main color. */
uniform float _MatCapMainStrength;
/** lilToon MatCap blend mode. Add mode is the most tested path currently. */
uniform float _MatCapBlendMode;
/** Cancels camera Z rotation for MatCap sampling. */
uniform float _MatCapZRotCancel;
/** Perspective correction amount for MatCap sampling. */
uniform float _MatCapPerspective;
/** VR parallax strength for MatCap sampling. */
uniform float _MatCapVRParallaxStrength;
/** Mipmap LOD bias for MatCap sampling. */
uniform float _MatCapLod;
/** Enables lilToon's rim light contribution. */
uniform float _UseRim;
/** Rim light color. */
uniform float _RimColor;
/** Optional rim light color texture. */
uniform float _RimColorTex;
/** Mixes rim color toward the main color. */
uniform float _RimMainStrength;
/** Normal contribution to the rim mask. */
uniform float _RimNormalStrength;
/** Rim mask threshold. */
uniform float _RimBorder;
/** Rim mask softness. */
uniform float _RimBlur;
/** Fresnel exponent used by the rim mask. */
uniform float _RimFresnelPower;
/** Lets lighting affect the rim contribution. */
uniform float _RimEnableLighting;
/** Masks rim contribution in shadowed areas. */
uniform float _RimShadowMask;
/** Masks rim contribution on backfaces. */
uniform float _RimBackfaceMask;
/** Applies material transparency to the rim contribution. */
uniform float _RimApplyTransparency;
/** lilToon rim blend mode. Add mode is the most tested path currently. */
uniform float _RimBlendMode;
/** VR parallax strength for rim sampling. */
uniform float _RimVRParallaxStrength;
/** Enables lilToon's directional backlight contribution. */
uniform float _UseBacklight;
/** Backlight color. */
uniform float _BacklightColor;
/** Optional backlight color texture. */
uniform float _BacklightColorTex;
/** Mixes backlight color toward the main color. */
uniform float _BacklightMainStrength;
/** Normal contribution to the backlight mask. */
uniform float _BacklightNormalStrength;
/** Backlight mask threshold. */
uniform float _BacklightBorder;
/** Backlight mask softness. */
uniform float _BacklightBlur;
/** Directional falloff exponent for backlight. */
uniform float _BacklightDirectivity;
/** View-direction contribution to backlight. */
uniform float _BacklightViewStrength;
/** Whether backlight is attenuated by received shadows. */
uniform float _BacklightReceiveShadow;
/** Masks backlight contribution on backfaces. */
uniform float _BacklightBackfaceMask;
/** Unity culling mode preserved from the material. Shader variants bake the active cull behavior. */
uniform float _Cull;
/** Unity ZWrite flag preserved from the material. Shader variants bake the active depth behavior. */
uniform float _ZWrite;
/** Imported Unity outline toggle. Godot renders outlines through a next_pass outline material. */
uniform float _UseOutline;
/** Unity lilToon transparent mode value preserved for reference; shader GUID drives import classification. */
uniform float _TransparentMode;
/** Imported outline color for round-trip and next_pass propagation. */
uniform float _OutlineColor;
/** Imported outline texture for round-trip and next_pass propagation. */
uniform float _OutlineTex;
/** Imported outline width for round-trip and next_pass propagation. */
uniform float _OutlineWidth;
/** Imported outline width mask for round-trip and next_pass propagation. */
uniform float _OutlineWidthMask;
/** Blends lighting toward unlit white-light behavior. */
uniform float _AsUnlit;
/** lilToon minimum light clamp. */
uniform float _LightMinLimit;
/** lilToon maximum light clamp. */
uniform float _LightMaxLimit;
/** Converts light color toward monochrome before toon shading. */
uniform float _MonochromeLighting;
/** Extra Godot alpha-to-coverage edge added above _Cutoff; keep 0 for Unity AlphaToMask parity. */
uniform float _GodotAlphaAntialiasingEdge;
#endif
#include "res://addons/liltoon_godot/shaders/liltoon_common.gdshaderinc"


void fragment() {
	lt_front_facing = FRONT_FACING ? 1.0 : 0.0;
	vec4 base = lt_base_color(UV);
	float alpha = lt_apply_alpha_mask(base.a, UV);
	if (alpha < _Cutoff) {
		discard;
	}
	float alpha_to_mask = step(0.5, _AlphaToMask);
	ALPHA = mix(1.0, alpha, alpha_to_mask);
	ALPHA_SCISSOR_THRESHOLD = _Cutoff * alpha_to_mask;
	ALPHA_ANTIALIASING_EDGE = _GodotAlphaAntialiasingEdge * alpha_to_mask;
	vec2 alpha_tex_size = _AlphaMaskMode >= 0.5 ? vec2(textureSize(_AlphaMask, 0)) : vec2(textureSize(_MainTex, 0));
	ALPHA_TEXTURE_COORDINATE = UV * max(alpha_tex_size, vec2(1.0));
	vec4 normal_data = lt_normal_map_data(UV);
	if (normal_data.a > 0.5) {
		NORMAL_MAP = normal_data.rgb;
		NORMAL_MAP_DEPTH = 1.0;
	}
	ALBEDO = base.rgb;
	ROUGHNESS = 1.0;
	METALLIC = 0.0;
	SPECULAR = 0.0;
}
