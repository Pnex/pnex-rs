// The tool of the tests of `tool.run`, compiled by them as a static program.
#include <stdio.h>
#include <string.h>
#include <unistd.h>

extern char **environ;

int main(int n, char **a) {
    const char *what = n > 1 ? a[1] : "";
    if (!strcmp(what, "env"))
        for (char **e = environ; *e; e++) puts(*e);
    if (!strcmp(what, "cat")) {
        FILE *f = fopen(a[2], "r");
        if (!f) return 1;
        for (int c; (c = fgetc(f)) != EOF;) putchar(c);
    }
    if (!strcmp(what, "fail")) {
        fputs("broken\n", stderr);
        return 3;
    }
    if (!strcmp(what, "hang")) {
        // The child keeps the output open after its parent.
        fork();
        sleep(60);
    }
    if (!strcmp(what, "flood"))
        for (int i = 0; i < 200000; i++) puts("a line that comes back again and again");
    return 0;
}
