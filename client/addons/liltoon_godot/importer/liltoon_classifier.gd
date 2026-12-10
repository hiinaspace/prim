# liltoon_classifier.gd
#
# Two-step classification for an imported Unity material:
#
#   1. classify_shader(guid) → identifies which lilToon source shader was used.
#      Returns a Dictionary with the shader's name + render mode (opaque /
#      cutout / transparent) + whether the source shader file includes the
#      outline pass.
#
#   2. resolve_variant(classifier_result, parsed_mat) → combines that with the
#      parsed material's _Cull / _ZWrite / _OutlineWidth to pick the final
#      Godot shader variant. Returns a Dictionary the importer can act on.
#
# Per PLAN.md, the source shader GUID is the AUTHORITATIVE classifier;
# `_TransparentMode` is treated as advisory only because Sana's hand-edited
# mats often have stale `_TransparentMode: 0` values that disagree with the
# shader the inspector assigned. `_UseOutline` is purely inspector state and
# is ignored for rendering.

@tool
extends RefCounted


# ---------------- Known lilToon shader GUIDs ----------------
# Each entry: { name: String, mode: "opaque"|"cutout"|"transparent",
#               outline: bool, lite: bool }
# Lite (ltsl*) variants are flagged but treated equivalently for now.
const SHADER_GUID_TABLE: Dictionary = {
	# Standard opaque/cutout/transparent.
	"df12117ecd77c31469c224178886498e": {"name": "lts",            "mode": "opaque",      "outline": false, "lite": false},
	"efa77a80ca0344749b4f19fdd5891cbe": {"name": "lts_o",          "mode": "opaque",      "outline": true,  "lite": false},
	"fba17785d6b2c594ab6c0303c834da65": {"name": "lts_oo",         "mode": "opaque",      "outline": true,  "lite": false},  # double outline -> single for MVP
	"85d6126cae43b6847aff4b13f4adb8ec": {"name": "lts_cutout",     "mode": "cutout",      "outline": false, "lite": false},
	"3b4aa19949601f046a20ca8bdaee929f": {"name": "lts_cutout_o",   "mode": "cutout",      "outline": true,  "lite": false},
	"3b3957e6c393b114bab6f835b4ed8f5d": {"name": "lts_cutout_oo",  "mode": "cutout",      "outline": true,  "lite": false},
	"165365ab7100a044ca85fc8c33548a62": {"name": "lts_trans",      "mode": "transparent", "outline": false, "lite": false},
	"3c79b10c7e0b2784aaa4c2f8dd17d55e": {"name": "lts_trans_o",    "mode": "transparent", "outline": true,  "lite": false},
	"0c762f24b85918a49812fc5690619178": {"name": "lts_trans_oo",   "mode": "transparent", "outline": true,  "lite": false},

	# Lite variants (ltsl*). lilToon's lite shaders are a stripped-down forward
	# path; for MVP we map them to the same Godot variants as the full versions.
	"381af8ba8e1740a41b9768ccfb0416c2": {"name": "ltsl",           "mode": "opaque",      "outline": false, "lite": true},
	"583a88005abb81a4ebbce757b4851a0d": {"name": "ltsl_o",         "mode": "opaque",      "outline": true,  "lite": true},
	"b957dce3d03ff5445ac989f8de643c7f": {"name": "ltsl_cutout",    "mode": "cutout",      "outline": false, "lite": true},
	"8cf5267d397b04846856f6d3d9561da0": {"name": "ltsl_cutout_o",  "mode": "cutout",      "outline": true,  "lite": true},
	"0e3ece1bd59542743bccadb21f68318e": {"name": "ltsl_trans",     "mode": "transparent", "outline": false, "lite": true},
	"1c12a37046f07ac4486881deaf0187ea": {"name": "ltsl_trans_o",   "mode": "transparent", "outline": true,  "lite": true},
}


# Classify by source shader GUID.
# Returns:
#   {
#     recognized: bool,             # true if guid is in SHADER_GUID_TABLE
#     shader_name: String,          # "lts_o", "lts_cutout_o", ..., or "<unknown>"
#     render_mode: String,          # "opaque" | "cutout" | "transparent"
#     has_outline: bool,            # source shader file has the outline pass
#     is_lite: bool,                # ltsl* variant
#   }
static func classify_shader(guid: String) -> Dictionary:
	if SHADER_GUID_TABLE.has(guid):
		var e: Dictionary = SHADER_GUID_TABLE[guid]
		return {
			"recognized": true,
			"shader_name": e.name,
			"render_mode": e.mode,
			"has_outline": e.outline,
			"is_lite": e.lite,
		}
	# Unknown GUID — caller can choose to warn or fall through to opaque.
	return {
		"recognized": false,
		"shader_name": "<unknown>",
		"render_mode": "opaque",
		"has_outline": false,
		"is_lite": false,
	}


# Combine the shader classification with the parsed material's runtime values
# to pick the final Godot shader variant.
#
# Returns:
#   {
#     variant: String,   # "opaque" | "cutout" | "trans" | "trans_zwrite"
#     cull_off: bool,    # true if _Cull == 0
#     outline: bool,     # true if source has outline AND _OutlineWidth > 0
#     mode_source: String, # "shader_guid" | "fallback"
#   }
static func resolve_variant(classifier_result: Dictionary, parsed_mat: Dictionary) -> Dictionary:
	var floats: Dictionary = parsed_mat.get("floats", {})
	var cull: int = int(floats.get("_Cull", 2))               # default back-cull
	var zwrite: int = int(floats.get("_ZWrite", 1))            # default zwrite on
	var outline_width: float = float(floats.get("_OutlineWidth", 0.0))

	var variant: String
	match classifier_result.render_mode:
		"opaque":
			variant = "opaque"
		"cutout":
			variant = "cutout"
		"transparent":
			# VRChat-style transparent mats default to zwrite-on for hair/face.
			# Use plain `trans` only when the material explicitly disables zwrite.
			variant = "trans_zwrite" if zwrite == 1 else "trans"
		_:
			variant = "opaque"

	return {
		"variant": variant,
		"cull_off": cull == 0,
		"outline": classifier_result.has_outline and outline_width > 0.0,
		"mode_source": "shader_guid" if classifier_result.recognized else "fallback",
	}


# Resolve to the right per-variant Godot shader path.
#   ("opaque",       false) -> liltoon_opaque.gdshader
#   ("opaque",       true)  -> liltoon_opaque_cull_off.gdshader
#   ("cutout",       false) -> liltoon_cutout.gdshader
#   ("cutout",       true)  -> liltoon_cutout_cull_off.gdshader
#   ("trans",        false) -> liltoon_trans.gdshader
#   ("trans",        true)  -> liltoon_trans_cull_off.gdshader
#   ("trans_zwrite", false) -> liltoon_trans_zwrite.gdshader
#   ("trans_zwrite", true)  -> liltoon_trans_zwrite_cull_off.gdshader
# Unknown variant strings fall back to opaque.
const _SHADER_DIR := "res://addons/liltoon_godot/shaders/"


static func resolve_shader_path(variant: String, cull_off: bool) -> String:
	var suffix: String = "_cull_off" if cull_off else ""
	match variant:
		"opaque":
			return "%sliltoon_opaque%s.gdshader" % [_SHADER_DIR, suffix]
		"cutout":
			return "%sliltoon_cutout%s.gdshader" % [_SHADER_DIR, suffix]
		"trans":
			return "%sliltoon_trans%s.gdshader" % [_SHADER_DIR, suffix]
		"trans_zwrite":
			return "%sliltoon_trans_zwrite%s.gdshader" % [_SHADER_DIR, suffix]
		_:
			# Unknown variant -- fall back to plain opaque so the import
			# at least produces a loadable .tres rather than failing.
			return "%sliltoon_opaque.gdshader" % _SHADER_DIR


static func resolve_outline_shader_path(cull_off: bool) -> String:
	var suffix: String = "_cull_off" if cull_off else ""
	return "%sliltoon_outline%s.gdshader" % [_SHADER_DIR, suffix]
