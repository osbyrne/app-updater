// Built with a pinned public key and product identity from the installing app.
#include <windows.h>
#include <msi.h>
#include <msiquery.h>
#include <stdint.h>
#include <stdio.h>
#include "monocypher-ed25519.h"
#include "identity.h"

static int matches(MSIHANDLE db, const wchar_t *query, const wchar_t *expected) {
    MSIHANDLE view = 0, record = 0;
    wchar_t result[256];
    DWORD size = 256;
    int ok = MsiDatabaseOpenViewW(db, query, &view) == ERROR_SUCCESS &&
        MsiViewExecute(view, 0) == ERROR_SUCCESS &&
        MsiViewFetch(view, &record) == ERROR_SUCCESS &&
        MsiRecordGetStringW(record, 1, result, &size) == ERROR_SUCCESS &&
        _wcsicmp(result, expected) == 0;
    if (record) MsiCloseHandle(record);
    if (view) MsiCloseHandle(view);
    return ok;
}

int wmain(int argc, wchar_t **argv) {
    if (argc != 4) return 1;
    FILE *sig = _wfopen(argv[2], L"rb");
    uint8_t signature[64];
    if (!sig || fread(signature, 1, 64, sig) != 64 || fgetc(sig) != EOF) return 2;
    fclose(sig);
    HANDLE file = CreateFileW(argv[1], GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    LARGE_INTEGER size;
    if (file == INVALID_HANDLE_VALUE || !GetFileSizeEx(file, &size) ||
        size.QuadPart <= 0 || size.QuadPart > 536870912) return 3;
    HANDLE mapping = CreateFileMappingW(file, NULL, PAGE_READONLY, 0, 0, NULL);
    if (!mapping) return 4;
    const uint8_t *bytes = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
    if (!bytes || crypto_ed25519_check(signature, public_key, bytes, (size_t)size.QuadPart)) return 5;
    MSIHANDLE db = 0;
    if (MsiOpenDatabaseW(argv[1], MSIDBOPEN_READONLY, &db) != ERROR_SUCCESS) return 6;
    int ok = matches(db, L"SELECT `Value` FROM `Property` WHERE `Property`='UpgradeCode'", upgrade_code) &&
        matches(db, L"SELECT `Value` FROM `Property` WHERE `Property`='ProductVersion'", argv[3]);
    MsiCloseHandle(db);
    UnmapViewOfFile(bytes);
    CloseHandle(mapping);
    CloseHandle(file);
    return ok ? 0 : 7;
}
