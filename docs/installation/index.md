---
title: Installation
nav_order: 2
---

# Installation

The recommended way is to set it up with Docker or Podman.

The application is small enough to be hosted on free-tier solutions in the cloud. Verified on the following cloud services:
- [Google Cloud](https://docs.cloud.google.com/free/docs/free-cloud-features#compute)

Other services have not been tested but should work.

## On the internet

Bocka must be reached over HTTPS, through a reverse proxy that you set up yourself. Finish the first setup before you make it public: the first person to open a new Bocka chooses the password.

Bocka limits failed logins by itself. If your reverse proxy can also limit the number of requests per visitor, turning that on gives extra protection, but it is not required.
