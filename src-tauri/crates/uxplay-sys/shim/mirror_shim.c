/* Thin C facade over UxPlay's raop + dnssd so Rust binds ~4 functions
 * instead of the 40-member raop_callbacks_t. Lifecycle logic is ported
 * from obs-airplay-receiver's airplay-source.c (start_server/stop_server). */
#include "mirror_shim.h"

#include <stdlib.h>
#include <string.h>

#include "raop.h"
#include "dnssd.h"
#include "stream.h"
#include "logger.h"

#ifdef _WIN32
#include <windows.h>
#define shim_sleep_ms(x) Sleep(x)
#else
#include <unistd.h>
#define shim_sleep_ms(x) usleep((x) * 1000)
#endif

#define MAX_VIDEO_PACKET_SIZE (32 * 1024 * 1024)
#define MAX_AUDIO_PACKET_SIZE (1024 * 1024)

struct mirror_server {
	raop_t *raop;
	dnssd_t *dnssd;
	int raop_registered;
	int airplay_registered;
	volatile int stopping;
	unsigned short port;
	mirror_callbacks_t cbs;
};

static void emit(mirror_server_t *s, int kind, int arg)
{
	if (s && !s->stopping && s->cbs.on_event)
		s->cbs.on_event(s->cbs.user, kind, arg);
}

static void cb_conn_init(void *cls) { emit(cls, MIRROR_EVT_CONN_INIT, 0); }
static void cb_conn_destroy(void *cls) { emit(cls, MIRROR_EVT_CONN_DESTROY, 0); }
static void cb_conn_reset(void *cls, int reason) { emit(cls, MIRROR_EVT_CONN_RESET, reason); }
static void cb_video_reset(void *cls, reset_type_t t) { emit(cls, MIRROR_EVT_VIDEO_RESET, (int)t); }
static void cb_conn_feedback(void *cls) { (void)cls; }
static void cb_conn_teardown(void *cls, bool *t96, bool *t110)
{
	if (t96 && t110 && *t110)
		emit(cls, MIRROR_EVT_TEARDOWN, 0);
}
static void cb_video_pause(void *cls) { (void)cls; }
static void cb_video_resume(void *cls) { (void)cls; }
static void cb_audio_flush(void *cls) { (void)cls; }
static void cb_video_flush(void *cls) { (void)cls; }
static void cb_audio_set_volume(void *cls, float v)
{
	mirror_server_t *s = cls;
	if (s && !s->stopping && s->cbs.on_volume)
		s->cbs.on_volume(s->cbs.user, v);
}
static double cb_audio_set_client_volume(void *cls)
{
	(void)cls;
	return 0.0; /* dB attenuation: 0 = full volume */
}
static void cb_audio_set_metadata(void *cls, const void *b, int l)
{
	(void)cls; (void)b; (void)l;
}
static void cb_audio_get_format(void *cls, unsigned char *ct, unsigned short *spf,
				bool *usingScreen, bool *isMedia, uint64_t *audioFormat)
{
	/* informational only: never write *ct, it is consumed by the RTP layer */
	(void)cls; (void)ct; (void)spf; (void)usingScreen; (void)isMedia; (void)audioFormat;
}
static int cb_video_set_codec(void *cls, video_codec_t codec)
{
	/* refuse H.265 so clients fall back to H.264 (WebCodecs/remux path) */
	(void)cls;
	return codec == VIDEO_CODEC_H265 ? -1 : 0;
}

static void cb_video_report_size(void *cls, float *ws, float *hs, float *w, float *h)
{
	mirror_server_t *s = cls;
	(void)w; (void)h;
	if (!s || s->stopping || !ws || !hs || !s->cbs.on_size)
		return;
	if (*ws <= 0.0f || *hs <= 0.0f || *ws > 8192.0f || *hs > 8192.0f)
		return;
	s->cbs.on_size(s->cbs.user, (int)*ws, (int)*hs);
}

static void cb_report_client_request(void *cls, char *deviceid, char *model, char *name, bool *admit)
{
	mirror_server_t *s = cls;
	if (admit)
		*admit = true;
	if (s && !s->stopping && s->cbs.on_client)
		s->cbs.on_client(s->cbs.user, deviceid ? deviceid : "", model ? model : "",
				 name ? name : "");
}

static void cb_video_process(void *cls, raop_ntp_t *ntp, video_decode_struct *d)
{
	mirror_server_t *s = cls;
	(void)ntp;
	if (!s || s->stopping || !d || !d->data || d->data_len <= 0 ||
	    d->data_len > MAX_VIDEO_PACKET_SIZE || !s->cbs.on_video)
		return;
	s->cbs.on_video(s->cbs.user, d->data, d->data_len, d->is_h265 ? 1 : 0, d->ntp_time_local);
}

static void cb_audio_process(void *cls, raop_ntp_t *ntp, audio_decode_struct *d)
{
	mirror_server_t *s = cls;
	(void)ntp;
	if (!s || s->stopping || !d || !d->data || d->data_len <= 0 ||
	    d->data_len > MAX_AUDIO_PACKET_SIZE || !s->cbs.on_audio)
		return;
	s->cbs.on_audio(s->cbs.user, d->data, d->data_len, d->ct, d->ntp_time_local);
}

static void cb_log(void *cls, int level, const char *msg)
{
	mirror_server_t *s = cls;
	if (s && msg && s->cbs.on_log)
		s->cbs.on_log(s->cbs.user, level, msg);
}

static int parse_hw_addr(const char *str, char *hw)
{
	int n = 0;
	size_t len = strlen(str);
	for (size_t i = 0; i + 1 < len + 1 && n < 6; i += 3)
		hw[n++] = (char)strtol(str + i, NULL, 16);
	return n;
}

void mirror_server_stop(mirror_server_t *s)
{
	if (!s)
		return;
	s->stopping = 1;
	/* join HTTP/RTP threads before unregistering: handlers read dnssd data */
	if (s->raop)
		raop_stop_httpd(s->raop);
	if (s->dnssd && s->raop_registered)
		dnssd_unregister_raop(s->dnssd);
	if (s->dnssd && s->airplay_registered)
		dnssd_unregister_airplay(s->dnssd);
	if (s->raop)
		raop_destroy(s->raop);
	if (s->dnssd)
		dnssd_destroy(s->dnssd);
	free(s);
}

mirror_server_t *mirror_server_start(const mirror_config_t *cfg, const mirror_callbacks_t *cbs,
				     int *err)
{
	*err = MIRROR_ERR_NONE;
	if (!cfg || !cbs || !cfg->name || !cfg->mac || !cfg->keyfile) {
		*err = MIRROR_ERR_ARGS;
		return NULL;
	}
	mirror_server_t *s = calloc(1, sizeof(*s));
	if (!s) {
		*err = MIRROR_ERR_ARGS;
		return NULL;
	}
	s->cbs = *cbs;

	raop_callbacks_t rc;
	memset(&rc, 0, sizeof(rc));
	rc.cls = s;
	rc.conn_init = cb_conn_init;
	rc.conn_destroy = cb_conn_destroy;
	rc.conn_reset = cb_conn_reset;
	rc.conn_teardown = cb_conn_teardown;
	rc.conn_feedback = cb_conn_feedback;
	rc.audio_process = cb_audio_process;
	rc.video_process = cb_video_process;
	rc.video_pause = cb_video_pause;
	rc.video_resume = cb_video_resume;
	rc.video_reset = cb_video_reset;
	rc.video_set_codec = cb_video_set_codec;
	rc.audio_flush = cb_audio_flush;
	rc.video_flush = cb_video_flush;
	rc.audio_set_volume = cb_audio_set_volume;
	rc.audio_set_client_volume = cb_audio_set_client_volume;
	rc.audio_get_format = cb_audio_get_format;
	rc.video_report_size = cb_video_report_size;
	rc.audio_set_metadata = cb_audio_set_metadata;
	rc.report_client_request = cb_report_client_request;

	s->raop = raop_init(&rc);
	if (!s->raop) {
		free(s);
		*err = MIRROR_ERR_RAOP_INIT;
		return NULL;
	}
	raop_set_log_callback(s->raop, cb_log, s);
	raop_set_log_level(s->raop, cfg->log_level);

	/* nohold=1: a new client takes over the slot; keyfile persists pairing */
	if (raop_init2(s->raop, 1, cfg->mac, cfg->keyfile) != 0) {
		/* raop_destroy asserts on NULL httpd before init2 succeeds */
		free(s->raop);
		free(s);
		*err = MIRROR_ERR_RAOP_INIT;
		return NULL;
	}

	if (cfg->width > 0)
		raop_set_plist(s->raop, "width", cfg->width);
	if (cfg->height > 0)
		raop_set_plist(s->raop, "height", cfg->height);
	if (cfg->fps > 0) {
		raop_set_plist(s->raop, "refreshRate", cfg->fps);
		raop_set_plist(s->raop, "maxFPS", cfg->fps);
	}

	unsigned short tcp[2] = {cfg->tcp_mirror_port, cfg->tcp_rtsp_port};
	unsigned short udp[3] = {cfg->udp_timing_port, cfg->udp_control_port, cfg->udp_data_port};
	raop_set_tcp_ports(s->raop, tcp);
	raop_set_udp_ports(s->raop, udp);

	unsigned short port = raop_get_port(s->raop);
	if (raop_start_httpd(s->raop, &port) < 0) {
		port = 0; /* pinned port busy: retry dynamic */
		if (raop_start_httpd(s->raop, &port) < 0) {
			raop_destroy(s->raop);
			free(s);
			*err = MIRROR_ERR_HTTPD;
			return NULL;
		}
	}
	raop_set_port(s->raop, port);
	s->port = port;
	shim_sleep_ms(100); /* let the httpd thread settle (as upstream plugin) */

	char hw[6];
	int hw_len = parse_hw_addr(cfg->mac, hw);
	int derr = 0;
	s->dnssd = dnssd_init(cfg->name, (int)strlen(cfg->name), hw, hw_len, &derr, 0);
	if (derr || !s->dnssd) {
		if (s->dnssd)
			dnssd_destroy(s->dnssd);
		s->dnssd = NULL;
		mirror_server_stop(s);
		*err = derr == DNSSD_ERROR_LIBNOTFOUND ? MIRROR_ERR_BONJOUR_MISSING : MIRROR_ERR_DNSSD;
		return NULL;
	}
	raop_set_dnssd(s->raop, s->dnssd);

	s->raop_registered = dnssd_register_raop(s->dnssd, port) == 0;
	s->airplay_registered = dnssd_register_airplay(s->dnssd, port) == 0;
	if (!s->raop_registered || !s->airplay_registered) {
		mirror_server_stop(s);
		*err = MIRROR_ERR_DNSSD_REGISTER;
		return NULL;
	}
	return s;
}

unsigned short mirror_server_port(const mirror_server_t *s)
{
	return s ? s->port : 0;
}
