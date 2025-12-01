#!/bin/bash
set -e

# 更新软件包列表
echo "Updating package lists..."
apt update

apt install -y git golang screen net-tools vim llvm-dev libclang-dev clang make pkg-config libssl-dev libgmp-dev libgmpxx4ldbl

# 安装 MySQL 服务器
echo "Installing MySQL server..."
apt install -y mysql-server

# 启动并设置开机自启
echo "Starting and enabling MySQL service..."
systemctl start mysql
systemctl enable mysql

# 设置 root 用户密码并进行安全配置
MYSQL_ROOT_PASSWORD="t2ucaCK2PW"  # <--- 请修改这里的密码

echo "Configuring MySQL secure installation..."

sudo mysql <<EOF
ALTER USER 'root'@'localhost' IDENTIFIED WITH mysql_native_password BY '${MYSQL_ROOT_PASSWORD}';
DELETE FROM mysql.user WHERE User='';
DELETE FROM mysql.user WHERE User='root' AND Host NOT IN ('localhost', '127.0.0.1', '::1');
DROP DATABASE IF EXISTS test;
DELETE FROM mysql.db WHERE Db='test' OR Db='test\\_%';
CREATE USER 'root'@'%' IDENTIFIED WITH mysql_native_password BY '${MYSQL_ROOT_PASSWORD}';
GRANT ALL PRIVILEGES ON *.* TO 'root'@'%' WITH GRANT OPTION;
FLUSH PRIVILEGES;
EOF

echo "MySQL root password set and basic security applied."

curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source $HOME/.cargo/env
rustup install nightly-2024-09-04
# step into repo root dir and execute then.
#rustup override set nightly
