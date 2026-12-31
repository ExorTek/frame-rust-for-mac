//! No-op OpenGL timer queries for mpv.
//!
//! mpv times every render pass with `GL_TIME_ELAPSED` queries, only for its statistics, and
//! cannot be told not to: on a GL 3.3+ context the functions are required. On Apple's OpenGL over
//! Metal, a draw inside a query flushes the Metal command buffer
//! (`GLDContextRec::loadCurrentQueries` -> `flushContext`), several times a frame. With these
//! stubs it is flushed once, at `flushBuffer`: a 1080p60 video's render thread spends about 13%
//! less time. The queries are never available, so mpv records no pass times.

use std::ffi::{CStr, c_void};

type GLenum = u32;
type GLuint = u32;
type GLint = i32;
type GLsizei = i32;
type GLboolean = u8;

const GL_TRUE: GLboolean = 1;

/// The stub for an OpenGL timer-query function, or `None` for any other name.
pub(super) fn stub(name: &CStr) -> Option<*mut c_void> {
    let address = match name.to_bytes() {
        b"glGenQueries" => gen_queries as *const (),
        b"glDeleteQueries" => delete_queries as *const (),
        b"glBeginQuery" => begin_query as *const (),
        b"glEndQuery" => end_query as *const (),
        b"glQueryCounter" => query_counter as *const (),
        b"glIsQuery" => is_query as *const (),
        b"glGetQueryObjectiv" => get_query_object_32 as *const (),
        b"glGetQueryObjectuiv" => get_query_object_32 as *const (),
        b"glGetQueryObjecti64v" => get_query_object_64 as *const (),
        b"glGetQueryObjectui64v" => get_query_object_64 as *const (),
        _ => return None,
    };
    Some(address.cast_mut().cast())
}

/// Hands out non-zero names; nothing is allocated.
unsafe extern "C" fn gen_queries(n: GLsizei, ids: *mut GLuint) {
    let Ok(count) = usize::try_from(n) else {
        return;
    };
    if ids.is_null() {
        return;
    }
    // SAFETY: OpenGL's contract: `ids` points to `n` writable names.
    let ids = unsafe { std::slice::from_raw_parts_mut(ids, count) };
    for (index, id) in (1..).zip(ids.iter_mut()) {
        *id = index;
    }
}

unsafe extern "C" fn delete_queries(_n: GLsizei, _ids: *const GLuint) {}

unsafe extern "C" fn begin_query(_target: GLenum, _id: GLuint) {}

unsafe extern "C" fn end_query(_target: GLenum) {}

unsafe extern "C" fn query_counter(_id: GLuint, _target: GLenum) {}

unsafe extern "C" fn is_query(_id: GLuint) -> GLboolean {
    GL_TRUE
}

/// `glGetQueryObject(u)iv`: never available, a result of zero.
unsafe extern "C" fn get_query_object_32(_id: GLuint, _pname: GLenum, params: *mut GLint) {
    if !params.is_null() {
        // SAFETY: OpenGL's contract: `params` points to one writable value.
        unsafe { params.write(0) };
    }
}

/// `glGetQueryObject(u)i64v`: a result of zero.
unsafe extern "C" fn get_query_object_64(_id: GLuint, _pname: GLenum, params: *mut i64) {
    if !params.is_null() {
        // SAFETY: OpenGL's contract: `params` points to one writable value.
        unsafe { params.write(0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `GL_QUERY_RESULT_AVAILABLE`.
    const QUERY_RESULT_AVAILABLE: GLenum = 0x8867;

    #[test]
    fn only_timer_query_functions_are_stubbed() {
        for name in [c"glGenQueries", c"glBeginQuery", c"glGetQueryObjectui64v"] {
            assert!(stub(name).is_some_and(|p| !p.is_null()), "{name:?}");
        }
        for name in [c"glDrawArrays", c"glGetQueryiv", c"glFlush"] {
            assert!(stub(name).is_none(), "{name:?}");
        }
    }

    #[test]
    fn generated_names_are_non_zero_and_results_never_available() {
        let mut ids = [0u32; 3];
        // SAFETY: `ids` holds three names.
        unsafe { gen_queries(3, ids.as_mut_ptr()) };
        assert!(ids.iter().all(|&id| id != 0));
        let mut available = 7;
        // SAFETY: one writable value.
        unsafe { get_query_object_32(ids[0], QUERY_RESULT_AVAILABLE, &raw mut available) };
        assert_eq!(available, 0);
    }
}
