FROM node:24-alpine3.25 AS page
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --ignore-scripts
COPY web/ ./
RUN npm run build

FROM rust:1.100-alpine3.25 AS build
RUN apk add --no-cache ca-certificates musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src/ src/
COPY --from=page /src/web/dist/ web/dist/
RUN cargo build --release --locked --bin blups

# binary only: `docker build --target binary --output .`
FROM scratch AS binary
COPY --from=build /src/target/release/blups /

FROM scratch
LABEL org.opencontainers.image.source=https://github.com/iceyio/blups
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=binary /blups /
ENV BLUPS_DATA=/data BLUPS_LISTEN=0.0.0.0:7700
EXPOSE 7700
ENTRYPOINT ["/blups"]
