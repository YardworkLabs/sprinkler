#pragma once
#include <stddef.h>
#include <stdint.h>

typedef struct { uint32_t kind, flags, max_len, reserved; } NetSyncField;
typedef struct { uint32_t port, max_peers, max_per_address, tick_rate; } NetSyncServeOptions;
typedef struct { float round_trip, jitter, age; } NetSyncLatency;
typedef struct { uint32_t low, high; } NetInstanceId;
typedef struct { uint32_t generation, route, instance_low, instance_high, stage, layout, content_version, spawn, buffered_bytes; } NetInstanceSceneInfo;
typedef struct { uint32_t kind, peer, other_low, other_high, identity_low, identity_high, reason, bytes, despawns; } NetInstanceCall;

uint32_t Sync_RegisterEntity(const uint8_t *name, size_t name_len, uint32_t relevance, float radius, const NetSyncField *fields, uint32_t fields_count, const uint8_t *names, size_t names_len);
uint32_t Sync_RegisterMessage(const uint8_t *name, size_t name_len, uint32_t kind, float per_second, uint32_t burst, const NetSyncField *fields, uint32_t fields_count, const uint8_t *names, size_t names_len);
uint32_t Sync_Serve(const NetSyncServeOptions *options, const uint8_t *bind, size_t bind_len, const uint8_t *origins, size_t origins_len);
uint32_t Sync_Join(const uint8_t *url, size_t url_len);
void Sync_Stop(void);
uint32_t Sync_Role(void);
uint32_t Sync_Port(void);
uint32_t Sync_Flush(const uint8_t *records, uint32_t records_count);
uint32_t Sync_Poll(uint8_t *records, uint32_t records_count);
uint32_t Sync_PollNeed(void);
uint32_t Sync_LastError(uint32_t offset, uint8_t *message, uint32_t message_count);
uint32_t Sync_Capabilities(void);
uint32_t Sync_LaunchRole(void);
uint32_t Sync_LaunchUrl(uint32_t offset, uint8_t *url, uint32_t url_count);
void Sync_Source(uint32_t kind, const uint8_t *name, size_t name_len, const uint8_t *member, size_t member_len, const uint8_t *file, size_t file_len, uint32_t line);
uint32_t Sync_RegisterEntityEx(const uint8_t *name, size_t name_len, uint32_t relevance, float radius, const NetSyncField *fields, uint32_t fields_count, const uint8_t *names, size_t names_len, uint32_t flags, float quantization);
uint32_t Sync_ReloadBegin(void);
uint32_t Sync_FormerName(const uint8_t *ty, size_t ty_len, const uint8_t *field, size_t field_len, const uint8_t *old, size_t old_len);
uint32_t Sync_ReloadCommit(void);
void Sync_ReloadCancel(void);
uint32_t Sync_TransportStart(uint32_t role, const NetSyncServeOptions *options);
uint32_t Sync_TransportAccept(uint32_t link, uint64_t identity, const uint8_t *address, size_t address_len);
uint32_t Sync_TransportReceive(uint32_t link, const uint8_t *packet, uint32_t packet_count);
void Sync_TransportClosed(uint32_t link, uint32_t reason);
uint32_t Sync_TransportPoll(uint8_t *records, uint32_t records_count);
uint32_t Sync_TransportNeed(void);
uint64_t Sync_TransportIdentity(uint32_t peer);
int32_t Sync_PeerLatency(uint32_t peer, NetSyncLatency *latency);
int32_t Sync_Probes(uint32_t interval_ms, uint32_t timeout_ms);
int32_t Sync_Predict(uint32_t entity, uint32_t enabled);
uint32_t Sync_PushInput(uint32_t entity, const uint8_t *input, uint32_t input_count);
uint32_t Sync_Inputs(uint32_t entity, uint8_t *records, uint32_t records_count);
int32_t Sync_PublishState(uint32_t entity, uint32_t processed, const uint8_t *state, uint32_t state_count);
uint32_t Sync_TakeCorrection(uint32_t entity, uint8_t *record, uint32_t record_count);
int32_t Sync_InputBurst(uint32_t entity, uint32_t burst);

int32_t Instances_Enable(void);
int32_t Instances_GetCurrent(NetInstanceId *id);
uint32_t Instances_Route(void);
int32_t Instances_IsReady(void);
int32_t Instances_Ready(uint32_t route);
int32_t Instances_IsPeerReady(uint32_t peer);
int32_t Instances_ClaimIdentity(uint32_t peer, uint32_t low, uint32_t high);
int32_t Instances_QueueTransfer(uint32_t peer, const NetInstanceId *destination, const uint8_t *data, uint32_t data_count, const uint32_t *despawns, uint32_t despawns_count);
int32_t Instances_Callback(NetInstanceCall *call);
uint32_t Instances_ReadCallback(uint32_t offset, uint8_t *data, uint32_t data_count);
int32_t Instances_Complete(uint32_t accepted, const uint8_t *data, uint32_t data_count, const uint32_t *despawns, uint32_t despawns_count);
int32_t Instances_ConfigureScenes(uint32_t enabled);
int32_t Instances_GetSceneTransition(NetInstanceSceneInfo *info);
int32_t Instances_ResolveScene(uint32_t generation, uint32_t layout, uint32_t content_version, uint32_t spawn);
int32_t Instances_InstallScene(uint32_t generation, uint32_t content_version);
int32_t Instances_ReadyScene(uint32_t generation);
int32_t Instances_FailScene(uint32_t generation);

void ember_nds_net_seed(uint32_t low, uint32_t high);
uint32_t ember_nds_net_socket_errors(int32_t *last_errno);
__attribute__((noreturn)) void ember_nds_net_panic(const uint8_t *msg, size_t len);

#define EMBER_NDS_NET_LINK_READY       0
#define EMBER_NDS_NET_LINK_PENDING     1
#define EMBER_NDS_NET_LINK_NO_PROFILE  (-1)
#define EMBER_NDS_NET_LINK_NOT_FOUND   (-2)
#define EMBER_NDS_NET_LINK_REFUSED     (-3)
#define EMBER_NDS_NET_LINK_NO_ADDRESS  (-4)
#define EMBER_NDS_NET_LINK_RADIO       (-5)
#define EMBER_NDS_NET_LINK_LOST        (-6)
int32_t ember_nds_net_link(uint32_t join);
uint32_t ember_nds_net_millis(void);
