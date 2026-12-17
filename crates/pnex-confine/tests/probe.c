// Tries one thing and prints "done" or "refused". Compiled by the tests as a static program.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

static int tcp(int protocol) { return socket(AF_INET, SOCK_STREAM, protocol); }

static int attempt(int n, char **a) {
    struct sockaddr_in to = {.sin_family = AF_INET};
    inet_pton(AF_INET, "127.0.0.1", &to.sin_addr);
    if (n > 2) to.sin_port = htons(atoi(a[2]));
    const char *what = a[1];
    if (!strcmp(what, "read")) {
        char c;
        int fd = open(a[2], O_RDONLY);
        return fd >= 0 && read(fd, &c, 1) == 1;
    }
    if (!strcmp(what, "create")) return open(a[2], O_WRONLY | O_CREAT, 0600) >= 0;
    if (!strcmp(what, "truncate")) return truncate(a[2], 0) == 0;
    if (!strcmp(what, "exec")) {
        char *argv[] = {a[2], NULL};
        pid_t child = fork();
        if (child == 0) {
            execv(a[2], argv);
            _exit(99);
        }
        int status = 0;
        return waitpid(child, &status, 0) == child && status == 0;
    }
    if (!strcmp(what, "signal")) return kill(getppid(), 0) == 0;
    if (!strcmp(what, "allocate")) {
        size_t size = (size_t)atoi(a[2]) << 20;
        char *p = malloc(size);
        if (!p) return 0;
        memset(p, 1, size);
        return p[size - 1] == 1;
    }
    if (!strcmp(what, "connect")) return connect(tcp(0), (void *)&to, sizeof to) == 0;
    if (!strcmp(what, "fastopen"))
        return sendto(tcp(0), "x", 1, MSG_FASTOPEN, (void *)&to, sizeof to) == 1;
    if (!strcmp(what, "mptcp")) return tcp(262) >= 0;
    if (!strcmp(what, "listen")) return bind(tcp(0), (void *)&to, sizeof to) == 0;
    if (!strcmp(what, "udp")) return socket(AF_INET, SOCK_DGRAM, 0) >= 0;
    if (!strcmp(what, "unix")) return socket(AF_UNIX, SOCK_STREAM, 0) >= 0;
    return 0;
}

int main(int n, char **a) {
    puts(n > 1 && attempt(n, a) ? "done" : "refused");
    return 0;
}
