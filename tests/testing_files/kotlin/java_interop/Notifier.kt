package com.example.kinterop

interface Notifier {
    fun sendCount(msg: String, n: Int)

    fun sendAll(ids: IntArray, names: Array<String>, tags: List<Int>)

    fun send(msg: String)
}
