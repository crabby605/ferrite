# Ferrite

Ferrite is a lightweight Minecraft server project written in Rust. The goal is for Java Edition and Bedrock Edition players to join the same world. The current build responds to Java Edition server-list requests and Bedrock Edition RakNet discovery pings. World entry and gameplay are still in development.

[![CI](https://github.com/crabby605/ferrite/actions/workflows/ci.yml/badge.svg)](https://github.com/crabby605/ferrite/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/language-Rust-dea584)](https://www.rust-lang.org/)
[![Release](https://img.shields.io/github/v/release/crabby605/ferrite)](https://github.com/crabby605/ferrite/releases/latest)
[![Last commit](https://img.shields.io/github/last-commit/crabby605/ferrite)](https://github.com/crabby605/ferrite/commits/main/)
[![Binary downloads](https://img.shields.io/github/downloads/crabby605/ferrite/total)](https://github.com/crabby605/ferrite/releases)

[Download Ferrite](https://github.com/crabby605/ferrite/releases/latest) · [Build status](https://github.com/crabby605/ferrite/actions) · [View the checklist](#checklist)

## Run locally

```sh
cargo run --locked --release
```

By default, Java status listens on `127.0.0.1:25565` over TCP and Bedrock 1.21.50 discovery listens on `127.0.0.1:19132` over UDP. To change both addresses, run:

```sh
cargo run --locked --release -- 127.0.0.1:25566 127.0.0.1:19133
```

A downloaded binary accepts the same two optional address arguments, in Java then Bedrock order. Ferrite reports zero player capacity while gameplay is in development.

## Checklist

- [x] Initialize the dependency-free Rust crate.
- [x] Implement Java Edition server-list status and latency pings.
- [x] Configure CI builds and tag-triggered binary releases.
- [ ] Run PaperMC with Geyser as a cross-play reference.
- [x] Implement Java 1.21.4 loopback development login and known-pack negotiation.
- [ ] Synchronize Java registries and enter the world.
- [x] Implement Bedrock RakNet discovery pings.
- [ ] Implement Bedrock session transport and world entry.
- [ ] Connect both editions to shared chunks, player state, and gameplay.
- [ ] Add world persistence and authenticated multiplayer.
- [ ] Verify mixed-edition multiplayer with real clients and measure resource usage.
- [ ] Publish and verify the first binary release.

## CI and releases

GitHub Actions checks formatting, runs Clippy and tests, and builds archives for Linux and macOS on x86-64 and ARM64, plus Windows on x86-64. Each successful build uploads its archive as an Actions artifact. Push a version tag such as `v0.1.0` to attach the archives to a GitHub Release.

## Compatibility reference

PaperMC and Geyser provide a reference setup for testing Java and Bedrock clients against the same server. [PaperMC setup](https://docs.papermc.io/paper/getting-started/) · [Geyser setup](https://geysermc.org/wiki/geyser/setup/)

## Project activity

Development sessions are tracked with [HackAI](https://github.com/crabby605/hackai).

[Download HackAI](https://github.com/crabby605/hackai/releases/latest)

To track work on your checkout, install the HackAI CLI and run these commands from the Ferrite directory.

```sh
hackai track
hackai login
hackai status
```
