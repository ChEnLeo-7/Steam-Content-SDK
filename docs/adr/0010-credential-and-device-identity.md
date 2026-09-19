# ADR 0010: Credential and Device Identity Contracts

Status: proposed

## Decision

The host owns secure credential persistence and device identity. The core receives explicit
providers and never persists plaintext passwords or tokens by default.
