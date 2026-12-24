#pragma once
#include <stddef.h>
#include <stdint.h>

char * _Nullable retriever_ios_call(const char * _Nonnull action, const uint8_t * _Nullable data,
                                  size_t length, void * _Nullable packet_flow);
void retriever_ios_free(char * _Nonnull response);
