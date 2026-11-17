// SPDX-License-Identifier: MIT
// Regression for NVIDIA/NeMo-Speech.cpp#72: frame headers crossing the
// transport buffer boundary must survive bursts, at every byte alignment.
#include "httplib.h"
#include <arpa/inet.h>
#include <atomic>
#include <chrono>
#include <csignal>
#include <iostream>
#include <stdexcept>
#include <string>
#include <thread>
#include <unistd.h>

static void write_bytes(int fd, const std::string &bytes) {
    size_t offset = 0;
    while (offset < bytes.size()) {
        auto size = send(fd, bytes.data() + offset, bytes.size() - offset, 0);
        if (size <= 0) throw std::runtime_error("send failed");
        offset += size;
    }
}
static std::string frame(size_t size) {
    std::string bytes;
    bytes.push_back(char(0x82)); bytes.push_back(char(0xfe));
    bytes.push_back(char(size >> 8)); bytes.push_back(char(size));
    const char mask[] = {9, 23, 37, 51};
    bytes.append(mask, 4);
    for (size_t n = 0; n < size; ++n) bytes.push_back(char((n % 128) ^ mask[n % 4]));
    return bytes;
}
int main() {
    std::signal(SIGPIPE, SIG_IGN);
    std::atomic<bool> queued{false};
    std::atomic<int> delivered{-1};
    httplib::Server server;
    server.WebSocket("/stream", [&](const httplib::Request &, httplib::ws::WebSocket &stream) {
        while (!queued.load()) std::this_thread::sleep_for(std::chrono::microseconds(100));
        int count = 0;
        std::string message;
        while (count < 65 && stream.read(message) == httplib::ws::ReadResult::Binary) ++count;
        delivered.store(count);
    });
    const int port = server.bind_to_any_port("127.0.0.1");
    if (port < 1) return 2;
    std::thread listener([&] { server.listen_after_bind(); });
    server.wait_until_ready();
    int failures = 0;
    for (int alignment = 0; alignment < 648; ++alignment) {
        queued.store(false); delivered.store(-1);
        int fd = socket(AF_INET, SOCK_STREAM, 0);
        sockaddr_in address{};
        address.sin_family = AF_INET; address.sin_port = htons(port);
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        if (connect(fd, (sockaddr *)&address, sizeof(address))) return 2;
        write_bytes(fd, "GET /stream HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n");
        std::string response;
        char byte;
        while (response.find("\r\n\r\n") == std::string::npos && recv(fd, &byte, 1, 0) == 1) response += byte;
        if (response.find("101") == std::string::npos) return 2;
        std::string burst = frame(alignment);
        for (int n = 0; n < 64; ++n) burst += frame(640);
        write_bytes(fd, burst); queued.store(true);
        auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
        while (delivered.load() < 0 && std::chrono::steady_clock::now() < deadline)
            std::this_thread::sleep_for(std::chrono::microseconds(100));
        if (delivered.load() != 65) ++failures;
        close(fd);
    }
    server.stop(); listener.join();
    std::cout << CPPHTTPLIB_VERSION << ": " << failures << " failing alignments / 648\n";
    return failures ? 1 : 0;
}
