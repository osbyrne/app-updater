#include <CommonCrypto/CommonDigest.h>
#include <errno.h>
#include <fcntl.h>
#include <fts.h>
#include <limits.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/file.h>
#include <unistd.h>

#include "vendor/monocypher/monocypher-ed25519.h"
#include "vendor/monocypher/monocypher.h"

extern char **environ;

// RFC 8032 compressed Ed25519 base point B (y = 4/5 mod 2^255 - 19).
static const uint8_t ED25519_BASE_POINT[32] = {
    0x58, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
};

// The 8 canonical small-order points on Ed25519 (order 1, 2, 4, or 8).
static const uint8_t ED25519_SMALL_ORDER[8][32] = {
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},
    {0x26, 0xe8, 0x95, 0x8f, 0xc2, 0xb2, 0x27, 0xb0,
     0x45, 0xc3, 0xf4, 0x89, 0xf2, 0xef, 0x98, 0xf0,
     0xd5, 0xdf, 0xac, 0x05, 0xd3, 0xc6, 0x33, 0x39,
     0xb1, 0x38, 0x02, 0x88, 0x6d, 0x53, 0xfc, 0x05},
    {0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f,
     0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67, 0x0f,
     0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6,
     0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac, 0x03, 0x7a},
    {0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
     0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
     0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
     0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f},
    {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
     0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80},
    {0x26, 0xe8, 0x95, 0x8f, 0xc2, 0xb2, 0x27, 0xb0,
     0x45, 0xc3, 0xf4, 0x89, 0xf2, 0xef, 0x98, 0xf0,
     0xd5, 0xdf, 0xac, 0x05, 0xd3, 0xc6, 0x33, 0x39,
     0xb1, 0x38, 0x02, 0x88, 0x6d, 0x53, 0xfc, 0x85},
    {0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f,
     0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67, 0x0f,
     0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6,
     0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac, 0x03, 0xfa},
};

static bool is_canonical_ed25519_y(const uint8_t pt[32]) {
    // Reject y >= p = 2^255 - 19 (little-endian: 0xed, 0xff*30, 0x7f).
    uint8_t top = pt[31] & 0x7f;
    if (top < 0x7f) {
        return true;
    }
    for (size_t i = 1; i < 31; i++) {
        if (pt[i] < 0xff) {
            return true;
        }
    }
    return pt[0] < 0xed;
}

static bool is_small_order_point(const uint8_t pt[32]) {
    for (size_t i = 0; i < 8; i++) {
        if (crypto_verify32(pt, ED25519_SMALL_ORDER[i]) == 0) {
            return true;
        }
    }
    return false;
}

static int hex_nibble(uint8_t c) {
    if (c >= '0' && c <= '9') return (int)(c - '0');
    if (c >= 'a' && c <= 'f') return (int)(c - 'a' + 10);
    if (c >= 'A' && c <= 'F') return (int)(c - 'A' + 10);
    return -1;
}

static bool copy_path(const uint8_t *src, size_t len, char out[PATH_MAX]) {
    if (src == NULL || len == 0 || len >= PATH_MAX) {
        return false;
    }
    if (memchr(src, 0, len) != NULL) {
        return false;
    }
    memcpy(out, src, len);
    out[len] = '\0';
    return true;
}

static void sha256_bytes(const uint8_t *data, size_t len, uint8_t digest[CC_SHA256_DIGEST_LENGTH]) {
    CC_SHA256_CTX ctx;
    CC_SHA256_Init(&ctx);
    size_t offset = 0;
    while (offset < len) {
        size_t chunk = len - offset;
        if (chunk > (size_t)UINT32_MAX) {
            chunk = (size_t)UINT32_MAX;
        }
        CC_SHA256_Update(&ctx, data + offset, (CC_LONG)chunk);
        offset += chunk;
    }
    CC_SHA256_Final(digest, &ctx);
}

int32_t mau_sha256_hex(
    const uint8_t *data,
    size_t len,
    uint8_t *hex_out,
    size_t hex_cap
) {
    if ((data == NULL && len > 0) || hex_out == NULL || hex_cap < 64) {
        return -1;
    }
    static const char HEX[] = "0123456789abcdef";
    uint8_t digest[CC_SHA256_DIGEST_LENGTH];
    sha256_bytes(data, len, digest);
    for (size_t i = 0; i < CC_SHA256_DIGEST_LENGTH; i++) {
        hex_out[i * 2] = (uint8_t)HEX[digest[i] >> 4];
        hex_out[i * 2 + 1] = (uint8_t)HEX[digest[i] & 0x0f];
    }
    return 0;
}

int32_t mau_sha256_verify(
    const uint8_t *data,
    size_t len,
    const uint8_t *hex_digest,
    size_t hex_len
) {
    if ((data == NULL && len > 0) || hex_digest == NULL || hex_len != 64) {
        return -1;
    }
    uint8_t expected[CC_SHA256_DIGEST_LENGTH];
    for (size_t i = 0; i < CC_SHA256_DIGEST_LENGTH; i++) {
        int hi = hex_nibble(hex_digest[i * 2]);
        int lo = hex_nibble(hex_digest[i * 2 + 1]);
        if (hi < 0 || lo < 0) {
            return -1;
        }
        expected[i] = (uint8_t)((hi << 4) | lo);
    }
    uint8_t actual[CC_SHA256_DIGEST_LENGTH];
    sha256_bytes(data, len, actual);
    return crypto_verify32(actual, expected) == 0 ? 0 : -1;
}

int32_t mau_ed25519_pubkey_valid(const uint8_t *pubkey, size_t pubkey_len) {
    if (pubkey == NULL || pubkey_len != 32) {
        return -1;
    }
    if (!is_canonical_ed25519_y(pubkey) || is_small_order_point(pubkey)) {
        return -1;
    }
    // Probe curve membership using Monocypher's audited decoder:
    // with R = B, S = 1, h = 0, [1]B - [0]A == B holds iff pubkey decodes on curve.
    uint8_t probe_sig[64];
    uint8_t zero_h[32];
    memset(probe_sig, 0, sizeof(probe_sig));
    memset(zero_h, 0, sizeof(zero_h));
    memcpy(probe_sig, ED25519_BASE_POINT, 32);
    probe_sig[32] = 1;
    return crypto_eddsa_check_equation(probe_sig, pubkey, zero_h) == 0 ? 0 : -1;
}

int32_t mau_ed25519_verify(
    const uint8_t *pubkey,
    size_t pubkey_len,
    const uint8_t *msg,
    size_t msg_len,
    const uint8_t *sig,
    size_t sig_len
) {
    if (mau_ed25519_pubkey_valid(pubkey, pubkey_len) != 0) {
        return -1;
    }
    if (sig == NULL || sig_len != 64 || (msg == NULL && msg_len > 0)) {
        return -1;
    }
    if (!is_canonical_ed25519_y(sig) || is_small_order_point(sig)) {
        return -1;
    }
    return crypto_ed25519_check(sig, pubkey, msg, msg_len) == 0 ? 0 : -1;
}

int32_t mau_ed25519_sign_test(
    const uint8_t *seed,
    size_t seed_len,
    const uint8_t *msg,
    size_t msg_len,
    uint8_t *sig_out,
    size_t sig_cap,
    uint8_t *pk_out,
    size_t pk_cap
) {
    if (seed == NULL || seed_len != 32 || (msg == NULL && msg_len > 0) ||
        sig_out == NULL || sig_cap < 64 || pk_out == NULL || pk_cap < 32) {
        return -1;
    }
    uint8_t seed_copy[32];
    uint8_t secret_key[64];
    memcpy(seed_copy, seed, 32);
    crypto_ed25519_key_pair(secret_key, pk_out, seed_copy);
    crypto_ed25519_sign(sig_out, secret_key, msg, msg_len);
    crypto_wipe(secret_key, sizeof(secret_key));
    return 0;
}

int32_t mau_check_writable_app(
    const uint8_t *app,
    size_t app_len,
    const uint8_t *parent,
    size_t parent_len
) {
    char app_path[PATH_MAX];
    char parent_path[PATH_MAX];
    if (!copy_path(app, app_len, app_path) || !copy_path(parent, parent_len, parent_path)) {
        return -1;
    }
    struct stat app_st;
    if (stat(app_path, &app_st) != 0) {
        return -1;
    }
    if (!S_ISDIR(app_st.st_mode)) {
        return 1;
    }
    if (access(parent_path, W_OK | X_OK) != 0) {
        return 2;
    }
    if (access(app_path, W_OK | X_OK) != 0) {
        return 3;
    }
    struct stat parent_st;
    if (stat(parent_path, &parent_st) != 0) {
        return -1;
    }
    if ((parent_st.st_mode & S_ISVTX) != 0) {
        uid_t euid = geteuid();
        if (euid != 0 && app_st.st_uid != euid && parent_st.st_uid != euid) {
            return 4;
        }
    }
    return 0;
}

int32_t mau_chmod_tree_writable(const uint8_t *root, size_t root_len) {
    char root_path[PATH_MAX];
    if (!copy_path(root, root_len, root_path)) {
        return -1;
    }
    char *paths[2] = {root_path, NULL};
    FTS *tree = fts_open(paths, FTS_PHYSICAL | FTS_NOCHDIR, NULL);
    if (tree == NULL) {
        return -1;
    }
    FTSENT *ent;
    while ((ent = fts_read(tree)) != NULL) {
        if (ent->fts_info == FTS_D && ent->fts_statp != NULL) {
            mode_t mode = (ent->fts_statp->st_mode & 07777) | 0700;
            (void)chmod(ent->fts_path, mode);
        }
    }
    fts_close(tree);
    return 0;
}

int32_t mau_chmod_path(const uint8_t *path, size_t path_len, uint32_t mode) {
    char buf[PATH_MAX];
    if (!copy_path(path, path_len, buf)) {
        return -1;
    }
    return chmod(buf, (mode_t)mode) == 0 ? 0 : -1;
}

int32_t mau_spawn_swap(
    uint32_t pid,
    const uint8_t *script,
    size_t script_len,
    const uint8_t *dir,
    size_t dir_len,
    const uint8_t *target,
    size_t target_len
) {
    if (script == NULL || script_len == 0 || memchr(script, 0, script_len) != NULL) {
        return -1;
    }
    char dir_path[PATH_MAX];
    char target_path[PATH_MAX];
    if (!copy_path(dir, dir_len, dir_path) || !copy_path(target, target_len, target_path)) {
        return -1;
    }
    char *script_buf = malloc(script_len + 1);
    if (script_buf == NULL) {
        return -1;
    }
    memcpy(script_buf, script, script_len);
    script_buf[script_len] = '\0';

    char pid_buf[32];
    snprintf(pid_buf, sizeof(pid_buf), "%u", pid);

    posix_spawn_file_actions_t actions;
    posix_spawnattr_t attrs;
    if (posix_spawn_file_actions_init(&actions) != 0) {
        free(script_buf);
        return -1;
    }
    if (posix_spawnattr_init(&attrs) != 0) {
        posix_spawn_file_actions_destroy(&actions);
        free(script_buf);
        return -1;
    }

    int rc = -1;
    // Hold the original bundle lock across the GUI exit and the detached handoff.
    int lock = open(target_path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW);
    int parent = open(dir_path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW);
    int replacement = parent < 0 ? -1 : openat(parent, "new.app", O_RDONLY | O_DIRECTORY | O_NOFOLLOW);
    if (parent >= 0) close(parent);
    struct stat dest, staging;
    if (lock >= 0 && flock(lock, LOCK_EX | LOCK_NB) == 0 &&
        replacement >= 0 && flock(replacement, LOCK_EX | LOCK_NB) == 0 &&
        fstat(lock, &dest) == 0 && fstat(replacement, &staging) == 0 &&
        dest.st_dev == staging.st_dev &&
        posix_spawn_file_actions_adddup2(&actions, lock, 90) == 0 &&
        posix_spawn_file_actions_adddup2(&actions, replacement, 91) == 0 &&
        posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0) == 0 &&
        posix_spawn_file_actions_addopen(&actions, STDOUT_FILENO, "/dev/null", O_WRONLY, 0) == 0 &&
        posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) == 0 &&
        posix_spawnattr_setflags(&attrs, POSIX_SPAWN_SETPGROUP) == 0 &&
        posix_spawnattr_setpgroup(&attrs, 0) == 0) {
        char *argv[] = {"/bin/sh", "-c", script_buf, "swap", pid_buf, dir_path, target_path, NULL};
        pid_t child = 0;
        if (posix_spawn(&child, "/bin/sh", &actions, &attrs, argv, environ) == 0) {
            rc = 0;
        }
    }

    if (lock >= 0) close(lock);
    if (replacement >= 0) close(replacement);
    posix_spawnattr_destroy(&attrs);
    posix_spawn_file_actions_destroy(&actions);
    free(script_buf);
    return rc;
}
