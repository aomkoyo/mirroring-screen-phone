//! Linking smoke test: pulls the whole static lib graph (UxPlay, plist, OpenSSL, pthreads).
use uxplay_sys::*;

#[test]
fn start_with_null_config_reports_args_error() {
    let mut err = 0;
    // SAFETY: the shim validates NULL cfg/cbs before touching them.
    let s = unsafe { mirror_server_start(std::ptr::null(), std::ptr::null(), &mut err) };
    assert!(s.is_null());
    assert_eq!(err, MIRROR_ERR_ARGS);
}

#[test]
fn aac_eld_decoder_opens() {
    // SAFETY: create/set_format/destroy on a decoder we own.
    unsafe {
        let d = audio_decoder_create();
        assert!(!d.is_null());
        assert!(audio_decoder_set_format(d, 8), "AAC-ELD (ct=8) must open");
        assert!(audio_decoder_set_format(d, 2), "ALAC (ct=2) must open");
        assert!(!audio_decoder_set_format(d, 99));
        audio_decoder_destroy(d);
    }
}
