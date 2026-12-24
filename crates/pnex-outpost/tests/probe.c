// The `ffprobe` of the tests of `s3.probe`: it reads the object in two jumps, tries the store
// itself, then says what it got in the words of the real one.
#include <arpa/inet.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int dial(int port) {
    struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(port)};
    to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    int s = socket(AF_INET, SOCK_STREAM, 0);
    return s >= 0 && !connect(s, (struct sockaddr *)&to, sizeof to) ? s : -1;
}

// `n` bytes of the object from `start`, after the head of the answer.
static int part(int port, const char *path, int start, char *out, int n) {
    char buf[4096] = "";
    int s = dial(port), got = 0, r;
    if (s < 0) return 0;
    dprintf(s, "GET %s HTTP/1.1\r\nRange: bytes=%d-\r\n\r\n", path, start);
    while (got < 4095 && (r = read(s, buf + got, 4095 - got)) > 0) got += r;
    close(s);
    char *body = strstr(buf, "\r\n\r\n");
    if (strncmp(buf, "HTTP/1.1 206", 12) || !body) return 0;
    memcpy(out, body + 4, n);
    return 1;
}

int main(int n, char **a) {
    int port = atoi(a[n - 1] + strlen("http://127.0.0.1:")), store = atoi(getenv("STORE"));
    const char *path = strchr(a[n - 1] + strlen("http://"), '/');
    char codec[9] = "", none[9];
    if (part(port, "/guessed", 0, none, 4)) return 2;
    if (socket(AF_INET, SOCK_DGRAM, 0) >= 0) return 4;
    if (!part(port, path, 0, codec, 4) || !part(port, path, 10, codec + 4, 4)) return 3;
    if (!strcmp(codec, "badbytes")) {
        puts("{\"error\":{\"code\":-1094995529,\"string\":\"Invalid data\"}}");
        return 1;
    }
    printf("{\"streams\":[{\"codec_type\":\"%s\",\"codec_name\":\"%s\",\"width\":1920,\"height\":0,"
           "\"tags\":{\"title\":\"private\"}}],"
           "\"format\":{\"format_name\":\"mov,mp4\",\"duration\":\"12.5\"}}\n",
           dial(store) < 0 ? "store closed" : "store open", codec);
    return 0;
}
