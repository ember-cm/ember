ALTER USER 'root'@'localhost' IDENTIFIED WITH auth_socket;
CREATE USER 'health'@'localhost' IDENTIFIED WITH auth_socket AS 'mysql';
