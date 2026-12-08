extends RefCounted
## Test and dev switches for the avatar code (PRIM_FAULT=no-normalize|bad-eye, PRIM_AVATAR_REMOTE=same).
## They are read only through here, and only a debug build honours them: in a release client the answer is always
## "", so setting the variable on a shipped client does nothing. (Same idea as `prim_session::test_hook` in Rust.)


## The value of environment variable `name`, or "" when this is not a debug build. `debug` is injectable for tests.
static func get_hook(name: String, debug: bool = OS.is_debug_build()) -> String:
	return OS.get_environment(name) if debug else ""
