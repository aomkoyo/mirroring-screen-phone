/* Patched for mirroring-screen-phone: Windows branch for static pthreads-win32
 * (no unistd.h/usleep on MSVC; pthread_t is a struct so no "handle = 0"). */
#ifndef THREADS_H
#define THREADS_H
#if defined(WIN32) || defined(_WIN32)
#include <windows.h>
#include <pthread.h>
#define sleepms(x) Sleep(x)
#define THREAD_CREATE(handle, func, arg) pthread_create(&(handle), NULL, func, arg)
#else
#include <pthread.h>
#include <unistd.h>
#define sleepms(x) usleep((x)*1000)
#define THREAD_CREATE(handle, func, arg) \
	if (pthread_create(&(handle), NULL, func, arg)) handle = 0
#endif
typedef pthread_t thread_handle_t;
#define THREAD_RETVAL void *
#define THREAD_JOIN(handle) pthread_join(handle, NULL)
typedef pthread_mutex_t mutex_handle_t;
typedef pthread_cond_t cond_handle_t;
#define MUTEX_CREATE(handle) pthread_mutex_init(&(handle), NULL)
#define MUTEX_LOCK(handle) pthread_mutex_lock(&(handle))
#define MUTEX_UNLOCK(handle) pthread_mutex_unlock(&(handle))
#define MUTEX_DESTROY(handle) pthread_mutex_destroy(&(handle))
#define COND_CREATE(handle) pthread_cond_init(&(handle), NULL)
#define COND_SIGNAL(handle) pthread_cond_signal(&(handle))
#define COND_DESTROY(handle) pthread_cond_destroy(&(handle))
#endif /* THREADS_H */
