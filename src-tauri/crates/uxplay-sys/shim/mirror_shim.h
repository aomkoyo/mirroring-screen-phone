#ifndef MIRROR_SHIM_H
#define MIRROR_SHIM_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct mirror_server mirror_server_t;

enum {
	MIRROR_EVT_CONN_INIT = 1,
	MIRROR_EVT_CONN_DESTROY = 2,
	MIRROR_EVT_CONN_RESET = 3,
	MIRROR_EVT_VIDEO_RESET = 4,
	MIRROR_EVT_TEARDOWN = 5,
};

enum {
	MIRROR_ERR_NONE = 0,
	MIRROR_ERR_ARGS = 1,
	MIRROR_ERR_RAOP_INIT = 2,
	MIRROR_ERR_HTTPD = 3,
	MIRROR_ERR_DNSSD = 4,
	MIRROR_ERR_BONJOUR_MISSING = 5,
	MIRROR_ERR_DNSSD_REGISTER = 6,
};

typedef struct {
	void *user;
	void (*on_video)(void *user, const uint8_t *data, int len, int is_h265, uint64_t ntp_local);
	void (*on_audio)(void *user, const uint8_t *data, int len, unsigned char ct, uint64_t ntp_local);
	void (*on_event)(void *user, int kind, int arg);
	void (*on_size)(void *user, int width, int height);
	void (*on_client)(void *user, const char *device_id, const char *model, const char *name);
	void (*on_volume)(void *user, float volume_db);
	void (*on_log)(void *user, int level, const char *msg);
} mirror_callbacks_t;

typedef struct {
	const char *name;    /* advertised receiver name */
	const char *mac;     /* "aa:bb:cc:dd:ee:ff", stable per slot */
	const char *keyfile; /* path for persistent pairing key ("" = ephemeral) */
	int width, height, fps;
	int log_level;
	unsigned short tcp_rtsp_port, tcp_mirror_port;
	unsigned short udp_timing_port, udp_control_port, udp_data_port;
} mirror_config_t;

mirror_server_t *mirror_server_start(const mirror_config_t *cfg, const mirror_callbacks_t *cbs, int *err);
unsigned short mirror_server_port(const mirror_server_t *s);
void mirror_server_stop(mirror_server_t *s);

#ifdef __cplusplus
}
#endif
#endif
