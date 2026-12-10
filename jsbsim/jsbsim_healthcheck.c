/*
 * jsbsim_healthcheck.c — Non-intrusive container health check for JSBSim.
 *
 * Verifies that PID 1 (or target --pid) is an active JSBSim process and owns
 * the TCP console socket inode configured by its aircraft XML (<input port="N"/>)
 * in TCP_LISTEN (0A) or TCP_ESTABLISHED (01) state, without opening a client
 * TCP connection against JSBSim's single-client FGInputSocket.
 */

#define _POSIX_C_SOURCE 200809L

#include <ctype.h>
#include <dirent.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define MAX_INODES 256

static int parse_aircraft_and_root(int pid, char *aircraft, size_t aircraft_sz,
                                   char *root_dir, size_t root_sz) {
    char path[64];
    snprintf(path, sizeof(path), "/proc/%d/cmdline", pid);
    FILE *fp = fopen(path, "rb");
    if (!fp) {
        return -1;
    }

    char buf[4096];
    size_t n = fread(buf, 1, sizeof(buf) - 1, fp);
    fclose(fp);
    if (n == 0) {
        return -1;
    }
    buf[n] = '\0';

    snprintf(root_dir, root_sz, "/usr/local/jsbsim");
    aircraft[0] = '\0';

    int has_jsbsim = 0;
    size_t idx = 0;
    while (idx < n) {
        const char *arg = &buf[idx];
        size_t len = strlen(arg);
        if (idx == 0 && strstr(arg, "JSBSim") != NULL) {
            has_jsbsim = 1;
        } else if (strncmp(arg, "--aircraft=", 11) == 0) {
            snprintf(aircraft, aircraft_sz, "%s", arg + 11);
        } else if (strncmp(arg, "--root=", 7) == 0) {
            snprintf(root_dir, root_sz, "%s", arg + 7);
        }
        idx += len + 1;
    }

    return has_jsbsim ? 0 : -1;
}

static int parse_aircraft_input_port(const char *root_dir, const char *aircraft) {
    if (aircraft[0] == '\0') {
        return 0;
    }
    for (const char *p = aircraft; *p != '\0'; ++p) {
        if (!isalnum((unsigned char)*p) && *p != '_' && *p != '-') {
            return -1;
        }
    }

    char xml_path[512];
    int written = snprintf(xml_path, sizeof(xml_path), "%s/aircraft/%s/%s.xml",
                           root_dir, aircraft, aircraft);
    if (written < 0 || (size_t)written >= sizeof(xml_path)) {
        return -1;
    }

    FILE *fp = fopen(xml_path, "r");
    if (!fp) {
        return -1;
    }

    char line[1024];
    int found_port = 0;
    int in_comment = 0;
    while (fgets(line, sizeof(line), fp) != NULL && found_port == 0) {
        const char *cursor = line;
        while (*cursor != '\0') {
            if (in_comment) {
                const char *end_comment = strstr(cursor, "-->");
                if (!end_comment) {
                    break;
                }
                in_comment = 0;
                cursor = end_comment + 3;
                continue;
            }
            const char *comment_start = strstr(cursor, "<!--");
            const char *inp = strstr(cursor, "<input");
            if (comment_start && (!inp || comment_start < inp)) {
                in_comment = 1;
                cursor = comment_start + 4;
                continue;
            }
            if (!inp) {
                break;
            }
            const char *port_attr = strstr(inp, "port=\"");
            if (port_attr && (!comment_start || port_attr < comment_start)) {
                port_attr += 6;
                char *endptr = NULL;
                long val = strtol(port_attr, &endptr, 10);
                if (endptr != port_attr && *endptr == '"' && val > 0 && val <= 65535) {
                    found_port = (int)val;
                    break;
                }
            }
            cursor = inp + 6;
        }
    }

    fclose(fp);
    return found_port;
}

static size_t collect_pid_socket_inodes(int pid, unsigned long *inodes, size_t cap) {
    char fd_dir[64];
    snprintf(fd_dir, sizeof(fd_dir), "/proc/%d/fd", pid);
    DIR *dir = opendir(fd_dir);
    if (!dir) {
        return 0;
    }

    size_t count = 0;
    struct dirent *ent = NULL;
    while ((ent = readdir(dir)) != NULL && count < cap) {
        if (ent->d_name[0] == '.') {
            continue;
        }
        char link_path[320];
        snprintf(link_path, sizeof(link_path), "%s/%s", fd_dir, ent->d_name);
        char target[128];
        ssize_t tlen = readlink(link_path, target, sizeof(target) - 1);
        if (tlen <= 0) {
            continue;
        }
        target[tlen] = '\0';
        if (strncmp(target, "socket:[", 8) == 0) {
            char *endptr = NULL;
            unsigned long ino = strtoul(target + 8, &endptr, 10);
            if (endptr != target + 8 && *endptr == ']' && ino > 0) {
                inodes[count++] = ino;
            }
        }
    }

    closedir(dir);
    return count;
}

static int check_proc_net_tcp(const char *net_path, unsigned int target_port,
                              const unsigned long *inodes, size_t inode_count) {
    FILE *fp = fopen(net_path, "r");
    if (!fp) {
        return 0;
    }

    char line[1024];
    /* Skip header line */
    if (fgets(line, sizeof(line), fp) == NULL) {
        fclose(fp);
        return 0;
    }

    int matched = 0;
    while (fgets(line, sizeof(line), fp) != NULL) {
        char local_addr[128];
        char rem_addr[128];
        unsigned int state = 0;
        unsigned long inode = 0;
        int parsed = sscanf(line, " %*d: %127s %127s %x %*s %*s %*s %*u %*d %lu",
                            local_addr, rem_addr, &state, &inode);
        if (parsed != 4 || inode == 0) {
            continue;
        }
        /* Accept TCP_ESTABLISHED (0x01) or TCP_LISTEN (0x0A) */
        if (state != 0x01U && state != 0x0AU) {
            continue;
        }
        const char *colon = strchr(local_addr, ':');
        if (!colon) {
            continue;
        }
        unsigned int lport = 0;
        if (sscanf(colon + 1, "%x", &lport) != 1) {
            continue;
        }
        if (target_port != 0 && lport != target_port) {
            continue;
        }
        for (size_t i = 0; i < inode_count; ++i) {
            if (inodes[i] == inode) {
                matched = 1;
                break;
            }
        }
        if (matched) {
            break;
        }
    }

    fclose(fp);
    return matched;
}

int main(int argc, char **argv) {
    int pid = 1;
    int explicit_port = 0;

    for (int i = 1; i < argc; ++i) {
        if (strncmp(argv[i], "--pid=", 6) == 0) {
            pid = atoi(argv[i] + 6);
        } else if (strncmp(argv[i], "--port=", 7) == 0) {
            explicit_port = atoi(argv[i] + 7);
        }
    }

    if (pid <= 0 || explicit_port < 0 || explicit_port > 65535) {
        return 1;
    }

    char aircraft[128];
    char root_dir[256];
    if (explicit_port == 0) {
        if (parse_aircraft_and_root(pid, aircraft, sizeof(aircraft),
                                    root_dir, sizeof(root_dir)) != 0) {
            return 1;
        }
        explicit_port = parse_aircraft_input_port(root_dir, aircraft);
        if (explicit_port <= 0) {
            return 1;
        }
    }

    unsigned long inodes[MAX_INODES];
    size_t inode_count = collect_pid_socket_inodes(pid, inodes, MAX_INODES);
    if (inode_count == 0) {
        return 1;
    }

    char tcp4_path[64];
    char tcp6_path[64];
    snprintf(tcp4_path, sizeof(tcp4_path), "/proc/%d/net/tcp", pid);
    snprintf(tcp6_path, sizeof(tcp6_path), "/proc/%d/net/tcp6", pid);

    if (check_proc_net_tcp(tcp4_path, (unsigned int)explicit_port, inodes, inode_count) ||
        check_proc_net_tcp(tcp6_path, (unsigned int)explicit_port, inodes, inode_count)) {
        return 0;
    }

    return 1;
}
