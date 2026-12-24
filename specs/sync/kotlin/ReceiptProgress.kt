package memoweave.syncwire

/** Display projection only, after transport has bound the authenticated issuer,
 * SourceRef and manifest digest. Network success alone never applies a receipt. */
class ReceiptProgress {
    var savedOnPhone=false; private set
    var storedOnPrimary=false; private set
    var processedAtMemorySeq:Long?=null; private set
    private var storageReceipt:String?=null
    fun transportSent() {}
    fun apply(receipt:ReceiptKind){
        when(receipt){
            ReceiptKind.SavedOnPhone->savedOnPhone=true
            is ReceiptKind.StoredOnPrimary->{
                require(storageReceipt==null || storageReceipt==receipt.storage_receipt)
                storageReceipt=receipt.storage_receipt;storedOnPrimary=true
            }
            is ReceiptKind.ProcessedAtMemorySeq->{
                require(storedOnPrimary && storageReceipt==receipt.storage_receipt)
                require(receipt.memory_seq in 1..9007199254740991L)
                processedAtMemorySeq=maxOf(processedAtMemorySeq?:0,receipt.memory_seq)
            }
        }
    }
}
