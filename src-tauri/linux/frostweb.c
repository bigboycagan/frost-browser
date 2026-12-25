/* Frost'un WebKitGTK sayfa islemine yuklenen eklentisi. Sayfa icerigine dokunmaz, iki soruya cevap verir:
 *   frost-who   bu sayfa hangi islemde? Kum havuzundaki islem kendi numarasini farkli gorur, bu yuzden
 *               islem ad alaninin kimligi (/proc/self/ns/pid) de gonderilir.
 *   frost-cold  soguk uyku: islemin bellegini takas alanina (zram) birak. Sayfa kapanmaz, geri gelince
 *               kaldigi yerden surer. */
#define _GNU_SOURCE
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <webkit2/webkit-web-extension.h>

#ifndef MADV_PAGEOUT
#define MADV_PAGEOUT 21
#endif

/* Yalnizca yazilabilir ozel bellek: dosyadan okunan kod zaten cekirdegin onbelleginde */
static guint64 page_out(void)
{
    FILE *f = fopen("/proc/self/maps", "re");
    if (!f) return 0;
    GArray *ranges = g_array_new(FALSE, FALSE, sizeof(unsigned long[2]));
    char line[512];
    while (fgets(line, sizeof line, f)) {
        unsigned long r[2];
        char perms[5] = "";
        if (sscanf(line, "%lx-%lx %4s", &r[0], &r[1], perms) == 3 && perms[0] == 'r' && perms[1] == 'w' && perms[3] == 'p' && !strstr(line, "[stack"))
            g_array_append_val(ranges, r);
    }
    fclose(f);
    guint64 done = 0;
    for (guint i = 0; i < ranges->len; i++) {
        unsigned long *r = (unsigned long *) (void *) (ranges->data + i * sizeof(unsigned long[2]));
        if (madvise((void *) r[0], r[1] - r[0], MADV_PAGEOUT) == 0) done += r[1] - r[0];
    }
    g_array_free(ranges, TRUE);
    return done;
}

static gboolean on_message(WebKitWebPage *page, WebKitUserMessage *msg, gpointer data)
{
    const char *name = webkit_user_message_get_name(msg);
    if (g_strcmp0(name, "frost-who") == 0) {
        char ns[64] = "";
        ssize_t n = readlink("/proc/self/ns/pid", ns, sizeof ns - 1);
        if (n < 0) n = 0;
        ns[n] = 0;
        webkit_user_message_send_reply(msg, webkit_user_message_new("frost-me", g_variant_new("(su)", ns, (guint32) getpid())));
        return TRUE;
    }
    if (g_strcmp0(name, "frost-cold") == 0) {
        webkit_user_message_send_reply(msg, webkit_user_message_new("frost-cold", g_variant_new_uint64(page_out())));
        return TRUE;
    }
    return FALSE;
}

static void on_page(WebKitWebExtension *ext, WebKitWebPage *page, gpointer data)
{
    g_signal_connect(page, "user-message-received", G_CALLBACK(on_message), NULL);
}

G_MODULE_EXPORT void webkit_web_extension_initialize(WebKitWebExtension *ext)
{
    g_signal_connect(ext, "page-created", G_CALLBACK(on_page), NULL);
}
