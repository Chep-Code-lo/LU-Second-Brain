// One process, no inherited handles, no network capabilities, no child processes.
// A per-turn user-scoped identity is removed after exit. No loopback exemption or firewall rule.
#define _WIN32_WINNT 0x0A00
#define COBJMACROS
#include <winsock2.h>
#include <afunix.h>
#include <windows.h>
#pragma warning(push)
#pragma warning(disable: 4201) /* unnamed union in the Windows SDK */
#include <netfw.h>
#pragma warning(pop)
#include <userenv.h>
#include <sddl.h>

// A capability token alone is insufficient evidence when the active Windows
// firewall policy is disabled or unobservable. This reads effective profile
// settings and never creates a firewall rule, exclusion or policy override.
BOOL lu_worker_filter_active(void) {
    INetFwPolicy2 *policy = NULL;
    long profiles = 0;
    HRESULT init = CoInitializeEx(NULL, COINIT_MULTITHREADED);
    if (FAILED(init) && init != RPC_E_CHANGED_MODE) return FALSE;
    HRESULT hr = CoCreateInstance(&CLSID_NetFwPolicy2, NULL, CLSCTX_INPROC_SERVER,
                                  &IID_INetFwPolicy2, (void **)&policy);
    BOOL active = FALSE;
    if (SUCCEEDED(hr) && SUCCEEDED(INetFwPolicy2_get_CurrentProfileTypes(policy, &profiles))
        && profiles > 0 && !(profiles & ~7L)) {
        active = TRUE;
        for (long bit = 1; bit <= 4; bit <<= 1) {
            VARIANT_BOOL enabled = VARIANT_FALSE;
            if ((profiles & bit) && (FAILED(INetFwPolicy2_get_FirewallEnabled(policy,
                    (NET_FW_PROFILE_TYPE2)bit, &enabled)) || enabled != VARIANT_TRUE)) active = FALSE;
        }
    }
    if (policy) INetFwPolicy2_Release(policy);
    if (SUCCEEDED(init)) CoUninitialize();
    return active;
}

static BOOL isolated_token(HANDLE process, PSID expected) {
    HANDLE token = NULL;
    DWORD size = 0, isolated = 0;
    TOKEN_GROUPS caps = {0};
    union { TOKEN_APPCONTAINER_INFORMATION info; BYTE data[256]; } package;
    if (!OpenProcessToken(process, TOKEN_QUERY, &token)) return FALSE;
    BOOL valid = GetTokenInformation(token, TokenIsAppContainer, &isolated, sizeof(isolated), &size)
        && isolated == 1
        && GetTokenInformation(token, TokenCapabilities, &caps, sizeof(caps), &size)
        && caps.GroupCount == 0
        && GetTokenInformation(token, TokenAppContainerSid, &package, sizeof(package), &size)
        && package.info.TokenAppContainer && EqualSid(package.info.TokenAppContainer, expected);
    CloseHandle(token);
    return valid;
}

// Only the newly created identity's Windows-owned folder can hold its model view.
DWORD lu_prepare_worker_identity(const WCHAR *identity, WCHAR *path, size_t capacity) {
    PSID sid = NULL;
    LPWSTR text = NULL, folder = NULL;
    HRESULT hr = CreateAppContainerProfile(identity, identity, L"LU isolated inference worker", NULL, 0, &sid);
    if (FAILED(hr)) return HRESULT_CODE(hr);
    DWORD error = ERROR_INVALID_DATA;
    if (ConvertSidToStringSidW(sid, &text) && SUCCEEDED(GetAppContainerFolderPath(text, &folder))
            && wcscpy_s(path, capacity, folder) == 0) error = ERROR_SUCCESS;
    if (folder) CoTaskMemFree(folder);
    if (text) LocalFree(text);
    FreeSid(sid);
    if (error) DeleteAppContainerProfile(identity);
    return error;
}

DWORD lu_create_isolated_worker(const WCHAR *identity, const WCHAR *exe, WCHAR *command,
    WCHAR *environment, const WCHAR *cwd, HANDLE *process, HANDLE *job_out, DWORD *stage) {
    PSID sid = NULL;
    STARTUPINFOEXW start = {0};
    PROCESS_INFORMATION child = {0};
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits = {0};
    SIZE_T bytes = 0;
    BOOL initialized = FALSE;
    HANDLE job = NULL;
    DWORD child_policy = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
    DWORD error = ERROR_ACCESS_DENIED;
    SECURITY_CAPABILITIES security = {0};
    *stage = 1;
    HRESULT registration = DeriveAppContainerSidFromAppContainerName(identity, &sid);
    if (FAILED(registration)) return HRESULT_CODE(registration);
    *stage = 2;
    security.AppContainerSid = sid;
    job = CreateJobObjectW(NULL, NULL);
    if (!job) goto cleanup;
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    if (!SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits, sizeof(limits))) goto cleanup;
    InitializeProcThreadAttributeList(NULL, 3, 0, &bytes);
    if (!bytes) goto cleanup;
    start.lpAttributeList = HeapAlloc(GetProcessHeap(), 0, bytes);
    if (!start.lpAttributeList || !InitializeProcThreadAttributeList(start.lpAttributeList, 3, 0, &bytes)) goto cleanup;
    initialized = TRUE;
    if (!UpdateProcThreadAttribute(start.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &security, sizeof(security), NULL, NULL)
        || !UpdateProcThreadAttribute(start.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &child_policy, sizeof(child_policy), NULL, NULL)
        || !UpdateProcThreadAttribute(start.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_JOB_LIST, &job, sizeof(job), NULL, NULL)) goto cleanup;
    start.StartupInfo.cb = sizeof(start);
    start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    *stage = 3;
    // A console-subsystem worker needs no console host. The restricted job
    // forbids child processes, and no standard handles are inherited.
    if (!CreateProcessW(exe, command, NULL, NULL, FALSE, CREATE_SUSPENDED | DETACHED_PROCESS |
        CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT, environment, cwd, &start.StartupInfo, &child)) {
        error = GetLastError(); goto cleanup;
    }
    *stage = 4;
    BOOL assigned = FALSE;
    if (!isolated_token(child.hProcess, sid) || !IsProcessInJob(child.hProcess, job, &assigned) || !assigned) goto cleanup;
    if (ResumeThread(child.hThread) == (DWORD)-1) goto cleanup;
    *process = child.hProcess;
    *job_out = job;
    job = NULL;
    child.hProcess = NULL;
    error = ERROR_SUCCESS;
cleanup:
    if (child.hProcess) { TerminateProcess(child.hProcess, 1); CloseHandle(child.hProcess); }
    if (child.hThread) CloseHandle(child.hThread);
    if (job) CloseHandle(job);
    if (initialized) DeleteProcThreadAttributeList(start.lpAttributeList);
    if (start.lpAttributeList) HeapFree(GetProcessHeap(), 0, start.lpAttributeList);
    if (sid) FreeSid(sid);
    return error;
}

HRESULT lu_drop_worker_identity(const WCHAR *identity) { return DeleteAppContainerProfile(identity); }

// Windows supplies the peer PID for this connected AF_UNIX stream. The caller
// holds the process handle while checking and before writing any bearer or data.
BOOL lu_worker_socket_peer(SOCKET socket, DWORD expected_pid) {
    DWORD pid = 0, bytes = 0;
    return expected_pid != 0 && WSAIoctl(socket, SIO_AF_UNIX_GETPEERPID,
        NULL, 0, &pid, sizeof(pid), &bytes, NULL, NULL) == 0 && pid == expected_pid;
}
